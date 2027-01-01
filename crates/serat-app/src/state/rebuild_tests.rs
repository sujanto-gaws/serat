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
    std::thread::spawn(move || rebuild_open_index(&parts, RebuildReason::UserRequested))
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

    fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
        self.0.expect_folder(folder);
    }
}

fn opened_again_during_a_rebuild(name: &str, before: impl FnOnce(&Path)) {
    let (state, dir) = opened(name);
    // The second opening is a switch: it closes only for an editor that says "saved" (#390).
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
        // As a close does, before it takes the handle.
        publisher.retire();
        rebuild_open_index(&parts, reason).expect("nothing to do");
        assert!(slot.lock().expect("slot").is_none());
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
