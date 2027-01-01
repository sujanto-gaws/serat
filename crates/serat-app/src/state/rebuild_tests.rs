//! A rebuild of the open vault's index runs outside the index actor, so it says for itself
//! that the index is still in use (#423, TC-228; FR-VLT-04, NFR-REL-01, ADR-0001,
//! ADR-0015). Every order here is made by a channel: nothing waits for time to pass.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use super::{AppState, RebuildParts, rebuild_open_index};
use crate::cli::Boot;
use crate::index::{IndexOpen, SeratIndexOpen};
use crate::ipc::{FlushAckArgs, IndexState, OpenVaultArgs, OpeningReason, RebuildReason};
use crate::settings::Settings;
use crate::startup::Startup;

fn wait_ready(state: &AppState) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !matches!(state.index_status().state, IndexState::Ready { .. }) {
        assert!(Instant::now() < deadline, "never Ready");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn args(dir: &Path) -> OpenVaultArgs {
    OpenVaultArgs {
        root: dir.display().to_string(),
    }
}

fn opened(name: &str) -> (AppState, crate::TestDir) {
    let dir = crate::test_temp_dir().join(format!("serat-rebuild-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
    let dir = crate::TestDir::new(dir);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO);
    state.open_vault(args(&dir)).expect("open");
    wait_ready(&state);
    (state, dir)
}

/// `state` with an editor that says "saved" to every closing: opening a vault over an open
/// one is a switch, and closes only for that answer (#390).
pub(super) fn with_editor(state: AppState) -> Arc<AppState> {
    let state = Arc::new(state);
    let editor = Arc::downgrade(&state);
    state.events.install_closing(move |c| {
        editor.upgrade().expect("state").flush_ack(&FlushAckArgs {
            vault_id: c.vault_id.clone(),
            attempt: c.attempt,
            saved: true,
        });
        true
    });
    state
}

/// A hook that says it was reached and waits to be let go, by a message or by the other
/// end being dropped.
struct Hold {
    hook: Arc<dyn Fn() + Send + Sync>,
    reached: Receiver<()>,
    release: Sender<()>,
}

fn hold() -> Hold {
    let (reach, reached) = channel();
    let (release, released) = channel();
    let released = Mutex::new(released);
    Hold {
        hook: Arc::new(move || {
            reach.send(()).expect("the test is waiting");
            let _ = released.lock().expect("released").recv();
        }),
        reached,
        release,
    }
}

fn start(parts: RebuildParts) -> std::thread::JoinHandle<Result<(), crate::ipc::IpcError>> {
    std::thread::spawn(move || rebuild_open_index(&parts, RebuildReason::UserRequested, None))
}

/// The second opening's actor, noting whether the rebuild had been let go when it ran.
struct Watched(SeratIndexOpen, Arc<AtomicBool>, Sender<bool>);

impl IndexOpen for Watched {
    fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
        let _ = self.2.send(self.1.load(Ordering::SeqCst));
        self.0.open(root, dir, publish);
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        self.0.into_handle()
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        self.0.install_commit_observer(observer);
    }

    fn expect_folder(&mut self, vault: std::sync::Arc<serat_vault::Vault>) {
        self.0.expect_folder(vault);
    }
}

fn opened_again_during_a_rebuild(name: &str, before: impl FnOnce(&Path)) {
    let (state, dir) = opened(name);
    let state = with_editor(state);
    let held = hold();
    let mut parts = state.rebuild_parts().expect("open");
    parts.hooks.taken = Some(held.hook);
    let end = hold();
    parts.hooks.ending = Some(end.hook);
    let rebuild = start(parts);
    held.reached.recv().expect("the rebuild has the handle");
    before(&dir);

    let let_go = Arc::new(AtomicBool::new(false));
    let (ran, actor) = channel();
    let second = state
        .open_vault_with(
            args(&dir),
            Watched(SeratIndexOpen::default(), Arc::clone(&let_go), ran),
        )
        .expect("open again");
    assert_eq!(
        second.index,
        IndexState::Opening {
            reason: Some(OpeningReason::PreviousIndexStillClosing),
        }
    );
    assert_eq!(state.detached.live_count(), 1);

    held.release.send(()).expect("release");
    end.reached.recv().expect("the rebuild is ending");
    assert_eq!(state.detached.live_count(), 1, "it has not let go yet");
    let_go.store(true, Ordering::SeqCst);
    end.release.send(()).expect("release");
    rebuild.join().expect("join").expect("a closed vault");
    assert!(
        actor
            .recv_timeout(Duration::from_secs(60))
            .expect("the actor ran"),
        "a second writer started while the rebuild had the index"
    );
    wait_ready(&state);
    assert_eq!(state.detached.live_count(), 0);
    state.close_vault();
}

#[test]
fn a_vault_opened_again_during_a_rebuild_waits_for_it() {
    opened_again_during_a_rebuild("again", |_| {});
}

// Unix, where the lock of #154 can be taken out by removing its file: a second opening
// would then be let in.
#[cfg(unix)]
#[test]
fn it_waits_also_when_the_index_lock_does_not_hold() {
    opened_again_during_a_rebuild("unlocked", |dir| {
        std::fs::remove_file(super::index_dir_for(dir).join("index.lock")).expect("the lock file");
    });
}

#[test]
fn a_close_just_as_a_rebuild_ends_leaves_no_handle_in_the_slot() {
    let (state, dir) = opened("ending");
    let held = hold();
    let mut parts = state.rebuild_parts().expect("open");
    parts.hooks.ending = Some(held.hook);
    let slot = Arc::clone(&parts.slot);
    let rebuild = start(parts);
    held.reached.recv().expect("the rebuild is ending");
    state.close_vault();
    held.release.send(()).expect("release");
    rebuild.join().expect("join").expect("a closed vault");
    assert!(
        slot.lock().expect("slot").is_none(),
        "a handle is left in a slot nobody looks at"
    );
    let root: PathBuf = std::fs::canonicalize(&*dir).expect("root");
    let again = serat_index::IndexHandle::open(&super::index_dir_for(&root)).expect("the lock");
    assert!(!again.opened_after_unclean_shutdown(), "not closed cleanly");
    again.close().expect("close");
}

#[test]
fn a_rebuild_for_a_vault_that_has_just_closed_only_closes_the_index() {
    for (reason, marked_clean) in [
        (RebuildReason::UserRequested, true),
        (RebuildReason::Corrupt, false),
    ] {
        let (state, dir) = opened(&format!("retired-{marked_clean}"));
        let parts = state.rebuild_parts().expect("open");
        let (publisher, slot) = (Arc::clone(&parts.publisher), Arc::clone(&parts.slot));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !parts.extraction.is_running() {
            assert!(Instant::now() < deadline, "the extraction queue never ran");
            std::thread::yield_now();
        }
        // As a close does, before it takes the handle.
        publisher.retire();
        rebuild_open_index(&parts, reason, None).expect("nothing to do");
        assert!(slot.lock().expect("slot").is_none());
        assert!(!parts.extraction.is_running(), "left over a closed writer");
        assert!(matches!(
            state.index_status().state,
            IndexState::Ready { .. }
        ));
        assert_eq!(state.detached.live_count(), 0);
        drop(parts);
        state.close_vault();
        let root: PathBuf = std::fs::canonicalize(&*dir).expect("root");
        let again = serat_index::IndexHandle::open(&super::index_dir_for(&root)).expect("the lock");
        assert_eq!(
            !again.opened_after_unclean_shutdown(),
            marked_clean,
            "{reason:?}"
        );
        again.close().expect("close");
    }
}

/// TC-228: a close ends a rebuild's wait for a held batch, so the vault opened again does
/// not wait for it. The batch is held by a lock on the new index, taken as the rebuild
/// reads its first file.
#[test]
fn a_vault_opened_again_while_a_rebuild_waits_for_a_held_batch_does_not_wait() {
    let (state, dir) = opened("held-wait");
    let state = with_editor(state);
    let db = serat_index::index_path(&super::index_dir_for(
        &std::fs::canonicalize(&*dir).expect("root"),
    ));
    let lock: Arc<Mutex<Option<rusqlite::Connection>>> = Arc::default();
    let (reach, reached) = channel();
    let taking = Arc::clone(&lock);
    let mut parts = state.rebuild_parts().expect("open");
    parts.hooks.loading = Some(Arc::new(move || {
        let mut held = taking.lock().expect("lock");
        if held.is_none() {
            let conn = rusqlite::Connection::open(&db).expect("db");
            conn.busy_timeout(Duration::from_secs(5)).expect("timeout");
            conn.execute_batch("BEGIN IMMEDIATE").expect("locked");
            *held = Some(conn);
            reach.send(()).expect("the test is waiting");
        }
    }));
    let rebuild = start(parts);
    reached
        .recv_timeout(Duration::from_secs(60))
        .expect("the rebuild reads");
    // Past the writer's busy timeout, after which the batch is held.
    std::thread::sleep(Duration::from_secs(7));
    assert!(!rebuild.is_finished(), "not waiting");

    let (ran, actor) = channel();
    let closed = Instant::now();
    state
        .open_vault_with(
            args(&dir),
            Watched(
                SeratIndexOpen::default(),
                Arc::new(AtomicBool::new(true)),
                ran,
            ),
        )
        .expect("open again");
    actor
        .recv_timeout(Duration::from_secs(60))
        .expect("the actor ran");
    let waited = closed.elapsed();
    lock.lock().expect("lock").take();
    // The wait the close ends is 30 s long. The bound only tells the two apart, and says
    // nothing of how soon a loaded machine gets there.
    assert!(
        waited < Duration::from_secs(20),
        "the actor started after {waited:?}"
    );
    assert!(rebuild.join().expect("join").is_err(), "nothing was built");
    wait_ready(&state);
    state.close_vault();
}

#[test]
fn a_rebuild_that_panics_lets_go_of_the_index() {
    let (state, dir) = opened("panics");
    let held = hold();
    let mut parts = state.rebuild_parts().expect("open");
    let wait = held.hook;
    parts.hooks.taken = Some(Arc::new(move || {
        wait();
        panic!("a rebuild that panics");
    }));
    let rebuild = start(parts);
    held.reached.recv().expect("the rebuild has the handle");
    assert_eq!(state.detached.live_count(), 1, "registered before the take");
    held.release.send(()).expect("release");
    assert!(rebuild.join().is_err(), "it panicked");
    assert_eq!(state.detached.live_count(), 0);

    state.close_vault();
    let next = state.open_vault(args(&dir)).expect("open");
    assert_eq!(next.index, IndexState::Opening { reason: None });
    wait_ready(&state);
    state.close_vault();
}

/// #455: the folder goes while a rebuild of the index in use reads the notes. The state is
/// `Unavailable` and not `Ready`; with the folder back a try has every note. The folder
/// watch never looks, so only the rebuild can say it. (Windows refuses the rename.)
#[cfg(unix)]
#[test]
fn a_folder_that_goes_during_a_rebuild_leaves_the_index_unavailable() {
    let base = crate::test_temp_dir().join(format!("serat-rebuild-swap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, away) = (base.join("vault"), base.join("away"));
    std::fs::create_dir_all(&root).expect("fixture");
    let _base = crate::TestDir::new(base);
    for n in 0..12 {
        std::fs::write(root.join(format!("{n}.md")), "text\n").expect("fixture");
    }
    let hour = Duration::from_secs(3600);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(super::OpenHooks {
        folder_timing: Some((hour, hour)),
        ..super::OpenHooks::default()
    });
    let vault_id = state.open_vault(args(&root)).expect("open").vault_id;
    wait_ready(&state);
    let mut parts = state.rebuild_parts().expect("open");
    let reads = std::sync::atomic::AtomicUsize::new(0);
    let swap = (root.clone(), away.clone());
    parts.hooks.loading = Some(Arc::new(move || {
        if reads.fetch_add(1, Ordering::SeqCst) == 10 {
            std::fs::rename(&swap.0, &swap.1).expect("move away");
            std::fs::create_dir(&swap.0).expect("the mount point");
        }
    }));
    let error = start(parts)
        .join()
        .expect("rebuild")
        .expect_err("no folder to build in");
    // The folder's sentence alone: the note that happened to be read says nothing.
    let sentence = serat_core::FolderProblem::NotRecognised.to_string();
    assert!(
        matches!(&error, crate::ipc::IpcError::Io { message, .. } if *message == sentence),
        "{error:?}"
    );
    let now = state.index_status().state;
    let said = format!("the index could not be rebuilt: {sentence}");
    assert!(
        matches!(&now, IndexState::Unavailable { message, .. } if *message == said),
        "{now:?}"
    );
    assert!(std::fs::read_dir(&root).expect("dir").next().is_none());

    std::fs::remove_dir(&root).expect("the mount point goes");
    std::fs::rename(&away, &root).expect("move back");
    state
        .retry_index(&crate::ipc::RetryIndexArgs { vault_id })
        .expect("try");
    wait_ready(&state);
    let now = state.index_status().state;
    assert!(
        matches!(now, IndexState::Ready { note_count: 12 }),
        "{now:?}"
    );
}

/// #399: a start that hangs on a dead drive does not hold back the folder watch, which
/// stops the queue without waiting.
#[test]
fn stopping_extraction_aside_does_not_wait_for_a_start() {
    let (state, _dir) = opened("start-hung");
    let parts = state.rebuild_parts().expect("open");
    parts.extraction.pause();
    parts.extraction.resume();
    let hung = hold();
    *parts.extraction.starting.lock().expect("hook") = Some(Arc::clone(&hung.hook));
    let extraction = Arc::clone(&parts.extraction);
    let starting = std::thread::spawn(move || extraction.start());
    hung.reached
        .recv_timeout(Duration::from_secs(60))
        .expect("the start");
    let (stopped, done) = channel();
    let extraction = Arc::clone(&parts.extraction);
    std::thread::spawn(move || {
        extraction.pause_aside();
        let _ = stopped.send(());
    });
    let waited = done.recv_timeout(Duration::from_secs(10));
    drop(hung.release);
    starting.join().expect("start");
    waited.expect("it waited for the start");
    assert!(!parts.extraction.is_running(), "the stopped start ran on");
}

/// An open vault with two notes that has had its `.serat/`, whose folder watch never
/// looks: only the rebuild can say anything of the folder.
#[cfg(unix)]
struct Unwatched {
    state: AppState,
    root: PathBuf,
    away: PathBuf,
    _base: crate::TestDir,
}

#[cfg(unix)]
fn unwatched(name: &str, no_identity: bool) -> Unwatched {
    let base = crate::test_temp_dir().join(format!("serat-rebuild-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, away) = (base.join("vault"), base.join("away"));
    std::fs::create_dir_all(root.join(".serat")).expect("fixture");
    for note in ["a.md", "b.md"] {
        std::fs::write(root.join(note), "text\n").expect("fixture");
    }
    let base = crate::TestDir::new(base);
    let hour = Duration::from_secs(3600);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(super::OpenHooks {
        no_identity,
        folder_timing: Some((hour, hour)),
        ..super::OpenHooks::default()
    });
    state.open_vault(args(&root)).expect("open");
    wait_ready(&state);
    // The notes are indexed after the first `Ready`.
    let slot = state.rebuild_parts().expect("open").slot;
    let indexed = || {
        let slot = slot.lock().expect("slot");
        slot.as_ref().and_then(|handle| handle.note_count().ok())
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while indexed() != Some(2) {
        assert!(Instant::now() < deadline, "not indexed");
        std::thread::sleep(Duration::from_millis(10));
    }
    Unwatched {
        state,
        root,
        away,
        _base: base,
    }
}

#[cfg(unix)]
fn rebuild(state: &AppState) -> Result<(), crate::ipc::IpcError> {
    let parts = state.rebuild_parts().expect("open");
    start(parts).join().expect("rebuild")
}

/// Nothing was removed: the state is `Ready`, and with the folder back the index has
/// both notes.
#[cfg(unix)]
fn assert_kept(vault: &Unwatched) {
    let now = vault.state.index_status().state;
    assert!(matches!(now, IndexState::Ready { .. }), "{now:?}");
    std::fs::rename(&vault.away, &vault.root).expect("move back");
    let slot = vault.state.rebuild_parts().expect("open").slot;
    let slot = slot.lock().expect("slot");
    let handle = slot.as_ref().expect("the old handle");
    assert_eq!(handle.note_count().expect("count"), 2);
}

/// #455: in a vault with one proof, the plain check would take the empty folder for the
/// vault. (Windows refuses the renames in these tests.)
#[cfg(unix)]
#[test]
fn a_rebuild_over_an_empty_folder_is_refused_with_one_proof() {
    let vault = unwatched("one-proof", true);
    std::fs::rename(&vault.root, &vault.away).expect("move away");
    std::fs::create_dir(&vault.root).expect("the mount point");
    rebuild(&vault.state).expect_err("refused");
    assert!(
        std::fs::read_dir(&vault.root)
            .expect("dir")
            .next()
            .is_none()
    );
    std::fs::remove_dir(&vault.root).expect("the mount point goes");
    assert_kept(&vault);
}

/// #455: a folder that cannot be looked at counts as a no: the old index is kept.
#[cfg(unix)]
#[test]
fn a_rebuild_in_a_folder_that_cannot_be_looked_at_is_refused() {
    let vault = unwatched("no-look", false);
    std::fs::rename(&vault.root, &vault.away).expect("move away");
    // A link to itself: every look ends in an error that is not "not found".
    std::os::unix::fs::symlink(&vault.root, &vault.root).expect("loop");
    rebuild(&vault.state).expect_err("refused");
    std::fs::remove_file(&vault.root).expect("the loop goes");
    assert_kept(&vault);
}

/// #455: the drive is back under another identity, with this session's token.
#[cfg(unix)]
#[test]
fn a_rebuild_runs_where_the_token_is_and_the_identity_is_another() {
    let vault = unwatched("token", false);
    let token = || {
        std::fs::read_dir(vault.root.join(".serat"))
            .expect(".serat")
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("session-"))
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !token() {
        assert!(Instant::now() < deadline, "no token");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::rename(&vault.root, &vault.away).expect("move away");
    copy(&vault.away, &vault.root);
    std::fs::write(vault.root.join("c.md"), "text\n").expect("a third note");
    rebuild(&vault.state).expect("rebuilt");
    let now = vault.state.index_status().state;
    assert!(
        matches!(now, IndexState::Ready { note_count: 3 }),
        "{now:?}"
    );
}

#[cfg(unix)]
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir(to).expect("copy");
    for entry in std::fs::read_dir(from).expect("copy").flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().expect("copy").is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// #455: where the question itself ends in an error during the build and no handle is
/// left, the user sees what the question said, not what the build made of it.
#[cfg(unix)]
#[test]
fn a_question_that_fails_during_a_rebuild_is_said_in_its_own_words() {
    let vault = unwatched("no-look-in-build", false);
    let mut parts = vault.state.rebuild_parts().expect("open");
    let swap = (vault.root.clone(), vault.away.clone());
    let done = AtomicBool::new(false);
    parts.hooks.loading = Some(Arc::new(move || {
        if !done.swap(true, Ordering::SeqCst) {
            std::fs::rename(&swap.0, &swap.1).expect("move away");
            std::os::unix::fs::symlink(&swap.0, &swap.0).expect("loop");
        }
    }));
    let error = start(parts)
        .join()
        .expect("rebuild")
        .expect_err("no folder to look at");
    let crate::ipc::IpcError::Io { message, .. } = &error else {
        panic!("{error:?}");
    };
    assert!(
        !message.contains("could not be listed"),
        "the build's words: {message}"
    );
    // The system's message alone: the question names no path.
    assert!(!message.contains("io error on"), "{message}");
    let now = vault.state.index_status().state;
    let said = format!("the index could not be rebuilt: {message}");
    assert!(
        matches!(&now, IndexState::Unavailable { message, .. } if *message == said),
        "{now:?}"
    );
}

/// #455: a refused rebuild says `Ready` with the notes the old index has, never with 0,
/// though the number cannot be read from a folder that is gone.
#[cfg(unix)]
#[test]
fn a_refused_rebuild_never_says_the_index_has_no_notes() {
    for reason in [RebuildReason::UserRequested, RebuildReason::Corrupt] {
        let vault = unwatched("no-zero", false);
        let statuses: Arc<Mutex<Vec<IndexState>>> = Arc::default();
        let said = Arc::clone(&statuses);
        vault.state.events.install(move |status| {
            said.lock().expect("statuses").push(status.state.clone());
        });
        // The last `Ready` has the three notes.
        std::fs::write(vault.root.join("c.md"), "text\n").expect("a third note");
        vault.state.rebuild_index().expect("rebuild");
        statuses.lock().expect("statuses").clear();
        std::fs::rename(&vault.root, &vault.away).expect("move away");
        let parts = vault.state.rebuild_parts().expect("open");
        rebuild_open_index(&parts, reason, None).expect_err("refused");
        let seen = statuses.lock().expect("statuses").clone();
        assert!(
            !seen.contains(&IndexState::Ready { note_count: 0 }),
            "{seen:?}"
        );
        let now = vault.state.index_status().state;
        assert_eq!(now, IndexState::Ready { note_count: 3 });
        std::fs::rename(&vault.away, &vault.root).expect("move back");
    }
}
