//! Task #390: a vault switch closes the old vault only once its text is saved
//! (architecture §3.1.1 item 6; NFR-REL-01, FR-EDT-01, FR-VLT-01; ADR-0016 §2, §4).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{AppState, OpenHooks};
use crate::cli::Boot;
use crate::ipc::{
    AppClosing, ClosingCancelled, FlushAckArgs, IndexRead, IndexState, IndexStatus, IpcError,
    NoteBufferArgs, OpenVaultArgs, Patch, Pos, ReadFileArgs, RetryIndexArgs, SavePatchArgs,
    SearchArgs, SearchOutcome,
};
use crate::settings::Settings;
use crate::startup::Startup;

/// Short, for the tests that wait it out.
const SHORT: Duration = Duration::from_millis(500);
/// Long, for the tests that must be answered before it.
const LONG: Duration = Duration::from_secs(30);

/// How the editor answers `app://closing`.
#[derive(Clone, Copy)]
enum Editor {
    /// Acks from inside the sink with this `saved`.
    Says(bool),
    /// Acks this attempt without `saved`.
    DoesNotSay,
    /// Never acks, or the test does it by hand.
    Silent,
    /// The event cannot be emitted.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    Closing(String, u32),
    Cancelled(String, u32),
    Opened(String),
}

struct Switch {
    state: Arc<AppState>,
    a: tempfile::TempDir,
    b: tempfile::TempDir,
    sent: Arc<Mutex<Vec<Sent>>>,
    editor: Arc<Mutex<Editor>>,
    a_id: String,
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn vault(note: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(note), "# Note\n").expect("fixture");
    dir
}

fn args(root: &Path) -> OpenVaultArgs {
    OpenVaultArgs {
        root: root.display().to_string(),
    }
}

fn ack(closing: &AppClosing, saved: bool) -> FlushAckArgs {
    FlushAckArgs {
        vault_id: closing.vault_id.clone(),
        attempt: closing.attempt,
        saved,
    }
}

impl Switch {
    /// A open with `n.md` in the editor, B ready to be picked.
    fn new(deadline: Duration, editor: Editor) -> Self {
        let switch = Self::with_no_note(deadline, editor, OpenHooks::default());
        switch.open_note();
        switch
    }

    /// A open and no note registered.
    fn with_no_note(deadline: Duration, editor: Editor, hooks: OpenHooks) -> Self {
        let (a, b) = (vault("n.md"), vault("other.md"));
        let mut state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_flush_deadline(deadline);
        state.hooks = hooks;
        let state = Arc::new(state);
        let sent: Arc<Mutex<Vec<Sent>>> = Arc::default();
        let editor = Arc::new(Mutex::new(editor));

        let (log, how) = (Arc::clone(&sent), Arc::clone(&editor));
        let acker = Arc::downgrade(&state);
        state.events.install_closing(move |c| {
            let how = *how.lock().expect("editor");
            if matches!(how, Editor::Unreachable) {
                return false;
            }
            log.lock()
                .expect("sent")
                .push(Sent::Closing(c.vault_id.clone(), c.attempt));
            let acker = acker.upgrade().expect("state");
            match how {
                Editor::Says(saved) => acker.flush_ack(&ack(c, saved)),
                Editor::DoesNotSay => {
                    let json = serde_json::json!({
                        "vault_id": c.vault_id,
                        "attempt": c.attempt,
                    });
                    acker.flush_ack(&serde_json::from_value(json).expect("an ack"));
                }
                Editor::Silent | Editor::Unreachable => {}
            }
            true
        });
        let log = Arc::clone(&sent);
        state.events.install_closing_cancelled(move |c| {
            log.lock()
                .expect("sent")
                .push(Sent::Cancelled(c.vault_id.clone(), c.attempt));
        });

        let a_id = state.open_vault(args(a.path())).expect("open A").vault_id;
        wait_until("Ready", || {
            matches!(state.index_status().state, IndexState::Ready { .. })
        });
        let log = Arc::clone(&sent);
        state.events.install_opened(move |o| {
            log.lock()
                .expect("sent")
                .push(Sent::Opened(o.vault_id.clone()));
        });
        Self {
            state,
            a,
            b,
            sent,
            editor,
            a_id,
        }
    }

    fn hash(&self) -> String {
        self.state
            .read_file(ReadFileArgs {
                path: "n.md".into(),
            })
            .expect("read")
            .hash
    }

    fn open_note(&self) {
        self.state
            .note_opened(&NoteBufferArgs {
                path: "n.md".into(),
                base_hash: self.hash(),
            })
            .expect("note opened");
    }

    /// `choose_vault` with B picked.
    fn choose_b(&self) -> Result<(), IpcError> {
        let b = self.b.path().to_path_buf();
        self.state
            .choose_vault_with(move || Some(b))
            .map(|opened| assert!(opened.is_some()))
    }

    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().expect("sent").clone()
    }

    fn last_vault(&self) -> Option<String> {
        self.state.lock_settings().last_vault.clone()
    }

    /// A patch that puts `text` at the start of A's note.
    fn patch(&self, text: &str) -> SavePatchArgs {
        SavePatchArgs {
            path: "n.md".into(),
            base_hash: self.hash(),
            patches: vec![Patch {
                from: Pos { line: 0, col: 0 },
                to: Pos { line: 0, col: 0 },
                insert: text.into(),
            }],
        }
    }

    fn on_disk_in_a(&self) -> String {
        std::fs::read_to_string(self.a.path().join("n.md")).expect("read")
    }

    /// A is open as it was, takes a save, and nothing of B exists.
    fn assert_a_untouched(&self, remembered: Option<String>) {
        assert_eq!(self.state.vault_id().as_deref(), Some(self.a_id.as_str()));
        self.state
            .save_patch(&self.patch("AFTER "))
            .expect("A still takes saves");
        assert!(self.on_disk_in_a().starts_with("AFTER "));
        assert!(!self.b.path().join(".serat").exists(), ".serat in B");
        assert_eq!(self.last_vault(), remembered);
        assert!(
            !self.sent().iter().any(|s| matches!(s, Sent::Opened(_))),
            "{:?}",
            self.sent()
        );
    }
}

fn refused(deadline: Duration, editor: Editor) {
    let switch = Switch::new(deadline, editor);
    let remembered = switch.last_vault();
    assert!(remembered.is_some());
    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    let expected = match editor {
        Editor::Unreachable => Vec::new(),
        _ => vec![
            Sent::Closing(switch.a_id.clone(), 1),
            Sent::Cancelled(switch.a_id.clone(), 1),
        ],
    };
    assert_eq!(switch.sent(), expected);
    switch.assert_a_untouched(remembered);
}

#[test]
fn an_editor_that_could_not_save_keeps_the_vault() {
    refused(LONG, Editor::Says(false));
}

#[test]
fn no_ack_keeps_the_vault() {
    refused(SHORT, Editor::Silent);
}

#[test]
fn an_ack_of_this_attempt_that_does_not_say_keeps_the_vault() {
    let started = Instant::now();
    refused(LONG, Editor::DoesNotSay);
    assert!(started.elapsed() < LONG, "the ack ended the wait");
}

#[test]
fn an_event_that_cannot_be_emitted_keeps_the_vault_and_is_not_withdrawn() {
    let started = Instant::now();
    refused(LONG, Editor::Unreachable);
    assert!(started.elapsed() < LONG, "nobody to wait for");
}

#[test]
fn a_note_whose_registration_was_refused_still_keeps_the_vault() {
    let switch = Switch::with_no_note(LONG, Editor::Says(false), OpenHooks::default());
    // The disk moved between the read and `note_opened`: the pane holds it unregistered.
    let read = switch.hash();
    std::fs::write(switch.a.path().join("n.md"), "# Changed\n").expect("external");
    assert!(
        switch
            .state
            .note_opened(&NoteBufferArgs {
                path: "n.md".into(),
                base_hash: read,
            })
            .is_err()
    );
    let remembered = switch.last_vault();
    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    assert_eq!(
        switch.sent(),
        [
            Sent::Closing(switch.a_id.clone(), 1),
            Sent::Cancelled(switch.a_id.clone(), 1),
        ]
    );
    switch.assert_a_untouched(remembered);
}

#[test]
fn a_saved_editor_lets_the_switch_happen_with_its_last_save_in_the_old_vault() {
    let switch = Switch::new(LONG, Editor::Silent);
    let patch = switch.patch("LAST ");
    std::thread::scope(|scope| {
        let switching = scope.spawn(|| switch.choose_b());
        wait_until("app://closing", || !switch.sent().is_empty());
        // What the editor's flush does: save, then say so.
        switch
            .state
            .save_patch(&patch)
            .expect("accepted during the wait");
        switch.state.flush_ack(&FlushAckArgs {
            vault_id: switch.a_id.clone(),
            attempt: 1,
            saved: true,
        });
        switching.join().expect("thread").expect("switched");
    });
    assert!(switch.on_disk_in_a().starts_with("LAST "));
    let b_id = switch.state.vault_id().expect("B is open");
    assert_ne!(b_id, switch.a_id);
    assert_eq!(
        switch.sent(),
        [Sent::Closing(switch.a_id.clone(), 1), Sent::Opened(b_id)]
    );
    let root = switch.state.vault_root().expect("open");
    assert_eq!(switch.last_vault(), Some(root.display().to_string()));
}

#[test]
fn the_first_answer_of_an_attempt_stands() {
    // Both orders, so that "first" is not mistaken for "`false` wins".
    for first in [false, true] {
        let switch = Switch::new(LONG, Editor::Silent);
        let answer = |saved| FlushAckArgs {
            vault_id: switch.a_id.clone(),
            attempt: 1,
            saved,
        };
        // Both from inside the sink, before the switch looks at either.
        let acker = Arc::downgrade(&switch.state);
        let (one, two) = (answer(first), answer(!first));
        switch.state.events.install_closing(move |_| {
            let state = acker.upgrade().expect("state");
            state.flush_ack(&one);
            state.flush_ack(&two);
            true
        });
        let switched = switch.choose_b();
        let kept = switch.state.vault_id().as_deref() == Some(switch.a_id.as_str());
        if first {
            switched.expect("switched");
            assert!(!kept);
        } else {
            assert!(matches!(switched, Err(IpcError::VaultNotClosed)));
            assert!(kept);
        }
    }
}

#[test]
fn a_late_ack_for_an_earlier_attempt_does_not_end_the_next_one() {
    let switch = Switch::new(LONG, Editor::Says(false));
    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    *switch.editor.lock().expect("editor") = Editor::Silent;
    let answer = |attempt| FlushAckArgs {
        vault_id: switch.a_id.clone(),
        attempt,
        saved: true,
    };
    std::thread::scope(|scope| {
        let switching = scope.spawn(|| switch.choose_b());
        wait_until("the second app://closing", || {
            switch
                .sent()
                .contains(&Sent::Closing(switch.a_id.clone(), 2))
        });
        switch.state.flush_ack(&answer(1));
        // As an ack without an attempt arrives.
        switch.state.flush_ack(&answer(0));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!switching.is_finished(), "a stale ack ended the wait");
        assert_eq!(
            switch.state.vault_id().as_deref(),
            Some(switch.a_id.as_str())
        );
        switch.state.flush_ack(&answer(2));
        switching.join().expect("thread").expect("switched");
    });
}

#[test]
fn a_save_that_hangs_does_not_hold_the_refusal() {
    let armed = Arc::new(AtomicBool::new(false));
    let (reached_tx, reached) = channel();
    let (release, released) = channel::<()>();
    let gate = Mutex::new((reached_tx, released));
    let hanging = Arc::clone(&armed);
    let hooks = OpenHooks {
        // Asked inside the save's read, under its hold of the open-vault lock.
        not_local: Some(Arc::new(move |path: &str| {
            if path == "n.md" && hanging.swap(false, Ordering::SeqCst) {
                let gate = gate.lock().expect("gate");
                gate.0.send(()).expect("reached");
                let _ = gate.1.recv_timeout(Duration::from_secs(60));
            }
            false
        })),
        ..OpenHooks::default()
    };
    let switch = Switch::with_no_note(SHORT, Editor::Silent, hooks);
    switch.open_note();
    let patch = switch.patch("SLOW ");
    armed.store(true, Ordering::SeqCst);
    let state = Arc::clone(&switch.state);
    let saving = std::thread::spawn(move || state.save_patch(&patch));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the save never hung");

    let started = Instant::now();
    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the refusal took {:?}",
        started.elapsed()
    );
    assert!(!saving.is_finished(), "the save is still hung");
    release.send(()).expect("release");
    saving.join().expect("thread").expect("it lands in A");
    assert!(switch.on_disk_in_a().starts_with("SLOW "));
}

#[test]
fn a_window_close_during_a_refused_switch_asks_again_and_closes_whatever_the_answer() {
    for second in [Editor::Says(false), Editor::Silent] {
        let switch = Switch::new(Duration::from_secs(2), Editor::Silent);
        let destroyed = Arc::new(AtomicBool::new(false));
        std::thread::scope(|scope| {
            let switching = scope.spawn(|| switch.choose_b());
            wait_until("app://closing", || !switch.sent().is_empty());
            let window = Arc::clone(&destroyed);
            assert!(crate::on_close_requested(&switch.state, move || {
                window.store(true, Ordering::SeqCst);
            }));
            // The window's own attempt is answered by `second`.
            *switch.editor.lock().expect("editor") = second;
            switch.state.flush_ack(&FlushAckArgs {
                vault_id: switch.a_id.clone(),
                attempt: 1,
                saved: false,
            });
            assert!(matches!(
                switching.join().expect("thread"),
                Err(IpcError::VaultNotClosed)
            ));
        });
        wait_until("the window to go", || destroyed.load(Ordering::SeqCst));
        assert!(switch.state.vault_id().is_none(), "closed");
        let a = || switch.a_id.clone();
        assert_eq!(
            switch.sent(),
            [
                Sent::Closing(a(), 1),
                Sent::Cancelled(a(), 1),
                Sent::Closing(a(), 2),
            ]
        );
    }
}

#[test]
fn nothing_is_asked_for_a_refused_folder_a_cancelled_dialog_or_the_first_vault() {
    // `Switch::new` opened A, the first vault, with the sinks installed.
    let switch = Switch::new(SHORT, Editor::Silent);
    assert_eq!(switch.sent(), []);
    let missing = switch.b.path().join("no-such-folder");
    assert!(matches!(
        switch.state.choose_vault_with(move || Some(missing)),
        Err(IpcError::VaultNotFound { .. })
    ));
    assert!(
        switch
            .state
            .choose_vault_with(|| None)
            .expect("a cancel")
            .is_none()
    );
    assert_eq!(switch.sent(), []);
    assert_eq!(
        switch.state.vault_id().as_deref(),
        Some(switch.a_id.as_str())
    );
}

// Task #391: the registry can miss the note the editor holds.
#[test]
fn a_window_close_after_a_refused_registration_still_asks_and_a_save_lands() {
    let switch = Switch::with_no_note(LONG, Editor::Silent, OpenHooks::default());
    std::fs::write(switch.a.path().join("m.md"), "# Other\n").expect("fixture");
    assert!(
        switch
            .state
            .note_opened(&NoteBufferArgs {
                path: "n.md".into(),
                base_hash: "00".repeat(32),
            })
            .is_err()
    );
    let other = switch
        .state
        .read_file(ReadFileArgs {
            path: "m.md".into(),
        })
        .expect("read");
    let destroyed = Arc::new(AtomicBool::new(false));
    let window = Arc::clone(&destroyed);
    assert!(crate::on_close_requested(&switch.state, move || {
        window.store(true, Ordering::SeqCst);
    }));
    wait_until("app://closing", || !switch.sent().is_empty());
    switch
        .state
        .save_patch(&SavePatchArgs {
            path: "m.md".into(),
            base_hash: other.hash,
            patches: switch.patch("LAST ").patches,
        })
        .expect("accepted during the wait");
    assert!(!destroyed.load(Ordering::SeqCst), "waiting for the ack");
    switch.state.flush_ack(&FlushAckArgs {
        vault_id: switch.a_id.clone(),
        attempt: 1,
        saved: true,
    });
    wait_until("the window to go", || destroyed.load(Ordering::SeqCst));
    let text = std::fs::read_to_string(switch.a.path().join("m.md")).expect("read");
    assert!(text.starts_with("LAST "), "{text}");
    assert!(switch.state.vault_id().is_none());
}

#[test]
fn the_cancelled_event_and_the_ack_have_the_contracts_json() {
    let cancelled = ClosingCancelled {
        vault_id: "v1".into(),
        attempt: 3,
    };
    assert_eq!(
        serde_json::to_value(&cancelled).expect("json"),
        serde_json::json!({ "vault_id": "v1", "attempt": 3 })
    );
    let old: FlushAckArgs =
        serde_json::from_value(serde_json::json!({ "vault_id": "v1" })).expect("an old ack");
    assert_eq!((old.attempt, old.saved), (0, false));
    assert_eq!(
        serde_json::to_value(IpcError::VaultNotClosed).expect("json"),
        serde_json::json!({ "kind": "vault_not_closed" })
    );
}

// Task #391: what a reloaded page asks.
#[test]
fn index_status_names_the_open_vault_and_the_event_does_not() {
    let switch = Switch::new(LONG, Editor::Says(true));
    let events: Arc<Mutex<Vec<IndexStatus>>> = Arc::default();
    let sink = Arc::clone(&events);
    switch
        .state
        .events
        .install(move |status| sink.lock().expect("events").push(status.clone()));
    switch.choose_b().expect("switched");
    let asked = switch.state.index_status();
    assert_eq!(Some(asked.vault_id.clone()), switch.state.vault_id());
    assert_ne!(asked.vault_id, switch.a_id);
    let root = switch.state.vault_root().expect("open");
    assert_eq!(asked.root, Some(root.display().to_string()));
    let events = events.lock().expect("events").clone();
    assert!(!events.is_empty());
    assert!(events.iter().all(|s| s.root.is_none()), "{events:?}");

    switch.state.close_vault();
    let none = switch.state.index_status();
    assert_eq!((none.vault_id.as_str(), none.root), ("", None));
    let json = serde_json::to_value(switch.state.index_status()).expect("json");
    assert!(json.get("root").is_none(), "{json}");
}

// Task #391: the index can send its last status before the vault is installed.
#[test]
fn a_status_is_sent_after_the_install_for_which_index_status_names_the_vault() {
    let dir = vault("n.md");
    let (ready_tx, ready) = channel::<String>();
    let ready = Mutex::new(ready);
    let held: Arc<Mutex<Option<String>>> = Arc::default();
    let holding = Arc::clone(&held);
    let mut state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO);
    state.hooks = OpenHooks {
        // Hold the install until the index has said it is ready.
        before_install: Some(Arc::new(move || {
            let id = ready
                .lock()
                .expect("ready")
                .recv_timeout(Duration::from_secs(30))
                .expect("Ready");
            // Past the publisher's throttle, so nothing is still owed.
            std::thread::sleep(Duration::from_millis(300));
            *holding.lock().expect("held") = Some(id);
        })),
        ..OpenHooks::default()
    };
    let state = Arc::new(state);
    let named = Arc::new(AtomicBool::new(false));
    let (seen, asker, install_held) = (
        Arc::clone(&named),
        Arc::downgrade(&state),
        Arc::clone(&held),
    );
    let ready_tx = Mutex::new(ready_tx);
    state.events.install(move |status| {
        if matches!(status.state, IndexState::Ready { .. }) {
            let _ = ready_tx.lock().expect("tx").send(status.vault_id.clone());
        }
        // Only what is sent once the hold has ended is asked about.
        let held = install_held.lock().expect("held").clone();
        if held.as_deref() == Some(status.vault_id.as_str())
            && let Some(state) = asker.upgrade()
            && state.index_status().vault_id == status.vault_id
        {
            seen.store(true, Ordering::SeqCst);
        }
    });
    let opened = state.open_vault(args(dir.path())).expect("open");
    wait_until("a status that names the vault", || {
        named.load(Ordering::SeqCst)
    });
    assert_eq!(state.index_status().vault_id, opened.vault_id);
    state.close_vault();
}

/// A refusal touches nothing of a rebuild that is running (#423): the save lands, and the
/// rebuild then gives the index back to the vault that stayed.
#[test]
fn a_switch_refused_during_a_rebuild_leaves_the_rebuild_and_the_vault() {
    let switch = Switch::new(LONG, Editor::Says(false));
    let remembered = switch.last_vault();
    let (reach, reached) = channel();
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let mut parts = switch.state.rebuild_parts().expect("open");
    parts.hooks.taken = Some(Arc::new(move || {
        reach.send(()).expect("the test is waiting");
        let _ = released.lock().expect("released").recv();
    }));
    let rebuild = std::thread::spawn(move || {
        super::rebuild_open_index(&parts, crate::ipc::RebuildReason::UserRequested, None)
    });
    reached.recv().expect("the rebuild has the handle");

    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    switch.assert_a_untouched(remembered);

    release.send(()).expect("release");
    rebuild.join().expect("join").expect("rebuilt");
    assert!(matches!(
        switch.state.index_status().state,
        IndexState::Ready { .. }
    ));
    assert_eq!(switch.state.detached.live_count(), 0);
    switch
        .state
        .save_patch(&switch.patch("wombatterm "))
        .expect("saved");
    wait_until("the save in the rebuilt index", || {
        matches!(
            switch.state.search(SearchArgs {
                query: "wombatterm".into(),
                offset: 0,
                limit: 10,
            }),
            Ok(IndexRead::Ready {
                value: SearchOutcome::Hits { items },
            }) if !items.is_empty()
        )
    });
}

/// The open vault's index gone as after a failed open: no handle, and `Unavailable`
/// (#394).
fn make_index_unavailable(state: &AppState) {
    state.release_index();
    let publisher = state.rebuild_parts().expect("open").publisher;
    publisher.publish(IndexState::Unavailable {
        message: "gone".into(),
        path: "index".into(),
    });
    assert!(matches!(
        state.index_status().state,
        IndexState::Unavailable { .. }
    ));
}

fn try_again(state: &AppState, vault_id: &str) -> Result<(), IpcError> {
    state.retry_index(&RetryIndexArgs {
        vault_id: vault_id.into(),
    })
}

/// The index comes back, and a save made now is found by search.
fn assert_index_back(switch: &Switch) {
    wait_until("Ready", || {
        matches!(switch.state.index_status().state, IndexState::Ready { .. })
    });
    switch
        .state
        .save_patch(&switch.patch("wombatterm "))
        .expect("saved");
    wait_until("the save in the index", || {
        matches!(
            switch.state.search(SearchArgs {
                query: "wombatterm".into(),
                offset: 0,
                limit: 10,
            }),
            Ok(IndexRead::Ready {
                value: SearchOutcome::Hits { items },
            }) if !items.is_empty()
        )
    });
}

#[test]
fn try_again_works_after_a_refused_switch() {
    let switch = Switch::new(LONG, Editor::Says(false));
    make_index_unavailable(&switch.state);
    assert!(matches!(switch.choose_b(), Err(IpcError::VaultNotClosed)));
    try_again(&switch.state, &switch.a_id).expect("retry");
    assert_index_back(&switch);
}

#[test]
fn try_again_pressed_during_a_switch_waits_for_the_refusal() {
    let switch = Switch::new(SHORT, Editor::Silent);
    make_index_unavailable(&switch.state);
    std::thread::scope(|scope| {
        let switching = scope.spawn(|| switch.choose_b());
        wait_until("app://closing", || !switch.sent().is_empty());
        try_again(&switch.state, &switch.a_id).expect("retry");
        // The switch holds `opening` until after it has withdrawn its question.
        assert_eq!(
            switch.sent().last(),
            Some(&Sent::Cancelled(switch.a_id.clone(), 1))
        );
        assert!(matches!(
            switching.join().expect("switch"),
            Err(IpcError::VaultNotClosed)
        ));
    });
    assert_index_back(&switch);
}

#[test]
fn a_late_try_again_for_the_old_vault_does_not_touch_the_new_one() {
    let switch = Switch::new(LONG, Editor::Says(true));
    make_index_unavailable(&switch.state);
    switch.choose_b().expect("switched");
    wait_until("Ready", || {
        matches!(switch.state.index_status().state, IndexState::Ready { .. })
    });
    // So that a try that did reach B would show.
    make_index_unavailable(&switch.state);
    assert!(matches!(
        try_again(&switch.state, &switch.a_id),
        Err(IpcError::VaultNotFound { .. })
    ));
    assert!(matches!(
        switch.state.index_status().state,
        IndexState::Unavailable { .. }
    ));
}
