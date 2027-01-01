//! The vault's folder goes away and comes back under an open vault (task #399;
//! NFR-REL-01, FR-VLT-04, FR-VLT-01; architecture §3.4, *When the vault folder goes away
//! while the vault is open*, rules 2 to 6). Rule 1's tests are `root_lost_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cli::Boot;
use crate::index::IndexOpen;
use crate::ipc::{
    AcceptVaultFolderArgs, CreateFolderArgs, ExternalChange, FlushAckArgs, IndexState, IoCause,
    IpcError, NoteBufferArgs, OpenVaultArgs, OpeningReason, Patch, Pos, ReadFileArgs,
    RebaseBufferArgs, RetryIndexArgs, SavePatchArgs, TreeMessage, VaultFolderProblem,
    WriteFileArgs,
};
use crate::settings::Settings;
use crate::startup::Startup;
use crate::state::{AppState, OpenHooks};

const NOTE: &str = "a.md";
const EVERY: Duration = Duration::from_millis(50);

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn token_there(root: &Path) -> bool {
    std::fs::read_dir(root.join(".serat")).is_ok_and(|dir| {
        dir.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("session-"))
    })
}

struct Open {
    dir: crate::TestDir,
    root: PathBuf,
    state: Arc<AppState>,
    vault_id: String,
    changes: Arc<Mutex<Vec<ExternalChange>>>,
}

impl Open {
    fn fixture(name: &str) -> crate::TestDir {
        let dir =
            crate::test_temp_dir().join(format!("serat-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("vault");
        std::fs::create_dir_all(&root).expect("fixture");
        std::fs::write(root.join(NOTE), "one\n").expect("fixture");
        crate::TestDir::new(dir)
    }

    fn new(name: &str, hooks: OpenHooks) -> Self {
        let dir = Self::fixture(name);
        Self::in_dir(dir, hooks, |state| state)
    }

    fn in_dir(
        dir: crate::TestDir,
        hooks: OpenHooks,
        adjust: impl FnOnce(AppState) -> AppState,
    ) -> Self {
        let root = dir.join("vault");
        let state = adjust(
            AppState::with_settings(
                Arc::new(Startup::begin()),
                Boot::default(),
                Settings::default(),
            )
            .with_walk_gate(Duration::ZERO)
            .with_open_hooks(hooks),
        );
        let state = Arc::new(state);
        let changes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&changes);
        state
            .events
            .install_external(move |c| sink.lock().expect("changes").push(c.clone()));
        let opened = state
            .open_vault(OpenVaultArgs {
                root: root.display().to_string(),
            })
            .expect("open");
        let open = Self {
            dir,
            root,
            state,
            vault_id: opened.vault_id,
            changes,
        };
        open.ready();
        wait_until("the token", || token_there(&open.root));
        open
    }

    fn quick(name: &str) -> Self {
        Self::new(
            name,
            OpenHooks {
                folder_timing: Some((EVERY, Duration::from_secs(30))),
                ..OpenHooks::default()
            },
        )
    }

    fn ready(&self) {
        wait_until("Ready", || {
            matches!(self.state.index_status().state, IndexState::Ready { .. })
        });
    }

    fn folder(&self) -> Option<VaultFolderProblem> {
        self.state.index_status().vault_folder
    }

    fn lost(&self, problem: VaultFolderProblem) {
        wait_until("the loss", || {
            self.folder() == Some(problem)
                && matches!(
                    self.state.index_status().state,
                    IndexState::Unavailable { .. }
                )
        });
    }

    fn back(&self) {
        wait_until("the return", || self.folder().is_none());
        self.ready();
    }

    fn away(&self) -> PathBuf {
        self.dir.join("away")
    }

    fn move_away(&self) {
        std::fs::rename(&self.root, self.away()).expect("move away");
    }

    fn move_back(&self) {
        std::fs::rename(self.away(), &self.root).expect("move back");
    }

    /// Open the note in a pane, and answer its base.
    fn pane(&self) -> String {
        let base = self
            .state
            .read_file(ReadFileArgs { path: NOTE.into() })
            .expect("read")
            .hash;
        self.state.note_opened(&buffer(&base)).expect("note_opened");
        base
    }

    /// Replace the note's one line, which is three letters long.
    fn save(&self, base: &str, line: &str) -> Result<String, IpcError> {
        let at = |col| Pos { line: 0, col };
        self.state
            .save_patch(&SavePatchArgs {
                path: NOTE.into(),
                base_hash: base.into(),
                patches: vec![Patch {
                    from: at(0),
                    to: at(3),
                    insert: line.into(),
                }],
            })
            .map(|written| written.hash)
    }

    fn try_again(&self) -> Result<(), IpcError> {
        self.state.retry_index(&RetryIndexArgs {
            vault_id: self.vault_id.clone(),
        })
    }

    /// A drive that comes back under another device number: a new folder at the path,
    /// with this session's token and `text` in the note.
    fn come_back_as_a_copy(&self, text: &str) {
        let copy = self.dir.join("copy");
        std::fs::create_dir_all(copy.join(".serat")).expect("copy");
        for entry in std::fs::read_dir(self.away().join(".serat")).expect(".serat") {
            let name = entry.expect("entry").file_name();
            if name.to_string_lossy().starts_with("session-") {
                std::fs::write(copy.join(".serat").join(name), "").expect("token");
            }
        }
        std::fs::write(copy.join(NOTE), text).expect("copy");
        std::fs::rename(&copy, &self.root).expect("in place");
        self.back();
    }

    /// Remove the session token from the folder while it is away.
    fn forget_token(&self) {
        for entry in std::fs::read_dir(self.away().join(".serat")).expect(".serat") {
            let entry = entry.expect("entry");
            if entry.file_name().to_string_lossy().starts_with("session-") {
                std::fs::remove_file(entry.path()).expect("token");
            }
        }
    }

    /// Take the vault's folder away and put another at its path, holding `files`.
    fn stranger(&self, files: &[(&str, &str)]) -> u32 {
        self.move_away();
        self.lost(VaultFolderProblem::Missing);
        // Made beside and moved in, so that no check sees it half filled.
        let beside = self.dir.join("stranger");
        std::fs::create_dir(&beside).expect("stranger");
        for (name, text) in files {
            std::fs::write(beside.join(name), text).expect("stranger");
        }
        std::fs::rename(&beside, &self.root).expect("in place");
        wait_until("not recognised", || {
            matches!(
                self.folder(),
                Some(VaultFolderProblem::NotRecognised { .. })
            )
        });
        match self.folder() {
            Some(VaultFolderProblem::NotRecognised { seen }) => seen,
            other => panic!("{other:?}"),
        }
    }

    fn accept(&self, seen: u32, open_notes: &[&str]) -> Result<bool, IpcError> {
        self.state.accept_vault_folder(&AcceptVaultFolderArgs {
            vault_id: self.vault_id.clone(),
            seen,
            open_notes: open_notes.iter().map(|&note| note.to_owned()).collect(),
        })
    }

    fn changes(&self) -> Vec<ExternalChange> {
        self.changes.lock().expect("changes").clone()
    }
}

fn buffer(base: &str) -> NoteBufferArgs {
    NoteBufferArgs {
        path: NOTE.into(),
        base_hash: base.into(),
    }
}

#[test]
fn a_folder_renamed_away_and_back_is_used_again() {
    let open = Open::quick("back");
    let base = open.pane();
    std::fs::write(open.root.join("b.md"), "b\n").expect("fixture");
    let tree = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&tree);
    open.state
        .open_tree(Arc::new(move |message| {
            sink.lock().expect("tree").push(message);
            true
        }))
        .expect("tree");
    wait_until("the listing", || {
        tree.lock()
            .expect("tree")
            .iter()
            .any(|m| matches!(m, TreeMessage::WalkSettled { .. }))
    });

    open.move_away();
    // The old watch follows the folder, and reports this under the path it was given.
    std::fs::remove_file(open.away().join("b.md")).expect("remove");
    open.lost(VaultFolderProblem::Missing);
    std::thread::sleep(EVERY * 20);
    // The tree keeps its last listing.
    assert!(
        !tree
            .lock()
            .expect("tree")
            .iter()
            .any(|m| matches!(m, TreeMessage::Remove { .. })),
        "{:?}",
        tree.lock().expect("tree")
    );
    assert!(
        !open.root.exists(),
        "something was made where the vault was"
    );
    assert!(
        matches!(
            open.try_again(),
            Err(IpcError::Io {
                cause: Some(IoCause::VaultFolderMissing),
                ref message,
                ..
            }) if message == "the vault folder is not there"
        ),
        "{:?}",
        open.try_again()
    );
    assert!(!open.root.exists(), "Try again made the folder");
    assert!(open.save(&base, "two").is_err());

    open.move_back();
    open.back();
    assert_eq!(open.state.index_status().vault_id, open.vault_id);
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    let base = open.save(&base, "two").expect("the pending save");

    std::fs::write(open.root.join(NOTE), "six\n").expect("outside change");
    wait_until("the outside change", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Changed { base_hash, .. } if *base_hash == base))
    });
}

#[test]
fn a_folder_of_something_else_is_left_alone() {
    let open = Open::quick("stranger");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);

    let stranger = |text: &str| {
        std::fs::create_dir_all(&open.root).expect("stranger");
        std::fs::write(open.root.join(NOTE), text).expect("stranger");
    };
    stranger("theirs\n");
    open.lost(VaultFolderProblem::NotRecognised { seen: 1 });
    assert!(matches!(
        open.try_again(),
        Err(IpcError::Io {
            cause: Some(IoCause::VaultFolderNotRecognised),
            ..
        })
    ));
    std::thread::sleep(EVERY * 6);
    assert_eq!(
        open.folder(),
        Some(VaultFolderProblem::NotRecognised { seen: 1 })
    );
    assert!(!open.root.join(".serat").exists());
    assert_eq!(
        std::fs::read_to_string(open.root.join(NOTE)).expect("theirs"),
        "theirs\n"
    );

    // Kept, so that the next one cannot have its inode.
    std::fs::rename(&open.root, open.dir.join("first")).expect("swap");
    open.lost(VaultFolderProblem::Missing);
    stranger("theirs too\n");
    open.lost(VaultFolderProblem::NotRecognised { seen: 2 });

    std::fs::remove_dir_all(&open.root).expect("remove");
    open.move_back();
    open.back();
}

/// A drive that comes back under another device number, here a copy with the token.
#[test]
fn a_folder_with_the_token_is_back_and_its_changes_merge() {
    let open = Open::quick("token");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);

    open.come_back_as_a_copy("six\n");
    wait_until(
        "the change of the time away",
        || matches!(open.changes().as_slice(), [ExternalChange::Changed { base_hash, .. }, ..] if *base_hash == base),
    );
    assert!(open.state.request_external_diff(&buffer(&base)).is_ok());
    // The watcher watches the folder that is there now.
    std::fs::write(open.root.join("new.md"), "new\n").expect("write");
    wait_until("the new note", || {
        open.state
            .read_file(ReadFileArgs {
                path: "new.md".into(),
            })
            .is_ok()
    });
}

/// Rule 5: an older version that comes back with the folder is never merged.
#[test]
fn an_older_version_after_a_return_is_asked_about() {
    let open = Open::quick("older");
    let first = open.pane();
    let second = open.save(&first, "two").expect("save");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::write(open.away().join(NOTE), "one\n").expect("restore the older text");
    open.move_back();
    open.back();

    std::thread::sleep(EVERY * 6);
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    assert!(matches!(
        open.state.request_external_diff(&buffer(&second)),
        Err(IpcError::StaleHash { .. })
    ));
    assert!(matches!(
        open.save(&second, "six"),
        Err(IpcError::StaleHash { .. })
    ));
}

/// The same, where the token shows that the folder is the vault's: only the version this
/// session's own save replaced is held back.
#[test]
fn an_older_version_in_a_folder_with_the_token_is_asked_about() {
    let open = Open::quick("older-token");
    let first = open.pane();
    let second = open.save(&first, "two").expect("save");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    open.come_back_as_a_copy("one\n");

    std::thread::sleep(EVERY * 6);
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    assert!(matches!(
        open.state.request_external_diff(&buffer(&second)),
        Err(IpcError::StaleHash { .. })
    ));
}

/// Rule 5, *Take theirs*: the pane takes the file's text and saves it; from then on
/// changes arrive as ever.
#[test]
fn a_held_back_note_merges_again_once_it_is_saved() {
    let open = Open::quick("saved-there");
    let first = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::write(open.away().join(NOTE), "two\n").expect("changed while away");
    open.forget_token();
    open.move_back();
    open.back();

    let Err(IpcError::StaleHash { current_hash, .. }) =
        open.state.request_external_diff(&buffer(&first))
    else {
        panic!("not asked about");
    };
    let saved = open.save(&current_hash, "six").expect("the save there");
    std::fs::write(open.root.join(NOTE), "ten\n").expect("outside change");
    wait_until("the outside change", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Changed { base_hash, .. } if *base_hash == saved))
    });
}

/// Without a loss nothing changes: a restore arrives as ever.
#[test]
fn an_older_version_without_a_loss_is_merged() {
    let open = Open::quick("restore");
    let first = open.pane();
    let second = open.save(&first, "two").expect("save");
    std::fs::write(open.root.join(NOTE), "one\n").expect("restore");
    wait_until("the restore", || !open.changes().is_empty());
    assert!(matches!(
        open.state.request_external_diff(&buffer(&second)),
        Ok(Some(ExternalChange::Changed { .. }))
    ));
}

#[test]
fn a_check_that_hangs_is_not_answering_and_holds_nothing_up() {
    let hang = Arc::new(AtomicBool::new(false));
    let checks = Arc::new(AtomicUsize::new(0));
    let (held, counted) = (Arc::clone(&hang), Arc::clone(&checks));
    let open = Open::new(
        "hang",
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_millis(400))),
            folder_probe: Some(Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                while held.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            })),
            ..OpenHooks::default()
        },
    );

    hang.store(true, Ordering::SeqCst);
    open.lost(VaultFolderProblem::NotAnswering);
    let started = checks.load(Ordering::SeqCst);
    assert!(matches!(
        open.try_again(),
        Err(IpcError::Io { cause: None, ref message, .. })
            if message == "the vault folder is not answering"
    ));
    std::thread::sleep(EVERY * 10);
    assert_eq!(checks.load(Ordering::SeqCst), started, "a second check");

    hang.store(false, Ordering::SeqCst);
    open.back();

    // A close does not wait for it.
    hang.store(true, Ordering::SeqCst);
    open.lost(VaultFolderProblem::NotAnswering);
    let at = Instant::now();
    open.state.close_vault();
    assert!(at.elapsed() < Duration::from_secs(20), "{:?}", at.elapsed());
    hang.store(false, Ordering::SeqCst);
}

/// A hook that hangs whoever reaches it while the switch is on, and counts them.
#[derive(Default)]
struct Hang {
    on: Arc<AtomicBool>,
    reached: Arc<AtomicUsize>,
}

impl Hang {
    fn hook(&self) -> Arc<dyn Fn() + Send + Sync> {
        let (on, reached) = (Arc::clone(&self.on), Arc::clone(&self.reached));
        Arc::new(move || {
            reached.fetch_add(1, Ordering::SeqCst);
            while on.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    }

    fn set(&self, on: bool) {
        self.on.store(on, Ordering::SeqCst);
    }
}

/// An editor that says "saved" to every closing, and another folder to switch to.
fn switch_elsewhere(open: &Open) {
    let state = Arc::downgrade(&open.state);
    open.state.events.install_closing(move |c| {
        state.upgrade().expect("state").flush_ack(&FlushAckArgs {
            vault_id: c.vault_id.clone(),
            attempt: c.attempt,
            saved: true,
        });
        true
    });
    let other = open.dir.join("other");
    std::fs::create_dir_all(&other).expect("other");
    std::fs::write(other.join("b.md"), "b\n").expect("other");
    let opened = open
        .state
        .open_vault(OpenVaultArgs {
            root: other.display().to_string(),
        })
        .expect("switch");
    assert_ne!(opened.vault_id, open.vault_id);
    open.ready();
    assert_eq!(open.folder(), None);
}

fn close_the_window(open: &Open) {
    let opening = open.state.lock_opening();
    open.state
        .close_after_flush(&opening, Duration::from_millis(200));
    assert_eq!(open.state.vault_id(), None);
}

/// Well under anything a hang would take, and over what a loaded machine needs.
fn held_up_by(what: &str, act: impl FnOnce()) {
    let at = Instant::now();
    act();
    assert!(
        at.elapsed() < Duration::from_secs(30),
        "{what}: {:?}",
        at.elapsed()
    );
}

/// Section 8, test 3, serat-app's half: a note changed while the folder was away is never
/// saved over, and the pane gets the change as edits against its base, to merge with its
/// unsaved text or to find them in conflict (the front end's, ADR-0016 §4).
#[test]
fn a_note_changed_while_away_that_has_unsaved_text_is_not_saved_over() {
    let open = Open::quick("unsaved");
    std::fs::write(open.root.join(NOTE), "one\ntwo\n").expect("fixture");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    assert!(open.save(&base, "mine").is_err());
    open.come_back_as_a_copy("one\nsix\n");

    assert!(matches!(
        open.save(&base, "my!"),
        Err(IpcError::StaleHash { .. })
    ));
    wait_until("the change", || !open.changes().is_empty());
    let [
        ExternalChange::Changed {
            base_hash,
            new_hash,
            edits,
            whole: false,
            ..
        },
    ] = &open.changes()[..]
    else {
        panic!("{:?}", open.changes());
    };
    assert_eq!(base_hash, &base);
    assert!(edits.iter().all(|e| e.from.line == 1), "{edits:?}");
    // The merge: the unsaved line and the other writer's.
    open.save(new_hash, "my!").expect("merged");
    assert_eq!(
        std::fs::read_to_string(open.root.join(NOTE)).expect("note"),
        "my!\nsix\n"
    );
}

/// Section 8, test 6's second half: the first identity, and no token.
#[test]
fn a_return_with_the_first_identity_and_no_token_asks() {
    let open = Open::quick("no-token");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    open.forget_token();
    std::fs::write(open.away().join(NOTE), "six\n").expect("changed while away");
    open.move_back();
    open.back();

    std::thread::sleep(EVERY * 6);
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    assert!(matches!(
        open.state.request_external_diff(&buffer(&base)),
        Err(IpcError::StaleHash { .. })
    ));
}

fn hung_check(name: &str) -> (Open, Hang) {
    let hang = Hang::default();
    let open = Open::new(
        name,
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_millis(400))),
            folder_probe: Some(hang.hook()),
            ..OpenHooks::default()
        },
    );
    hang.set(true);
    open.lost(VaultFolderProblem::NotAnswering);
    (open, hang)
}

#[test]
fn a_hung_check_does_not_hold_up_a_vault_switch() {
    let (open, hang) = hung_check("hang-switch");
    held_up_by("the switch", || switch_elsewhere(&open));
    hang.set(false);
}

#[test]
fn a_hung_check_does_not_hold_up_the_window() {
    let (open, hang) = hung_check("hang-window");
    held_up_by("the window", || close_the_window(&open));
    hang.set(false);
}

/// Lost, with the old index handle still being dropped.
fn hung_drop(name: &str) -> (Open, Hang) {
    let hang = Hang::default();
    hang.set(true);
    let open = Open::new(
        name,
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(30))),
            folder_drop: Some(hang.hook()),
            ..OpenHooks::default()
        },
    );
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    wait_until("the drop", || hang.reached.load(Ordering::SeqCst) == 1);
    assert_eq!(open.state.detached_writers().live_count(), 1);
    (open, hang)
}

#[test]
fn a_hung_drop_does_not_hold_up_closing_the_vault() {
    let (open, hang) = hung_drop("drop-close");
    held_up_by("the close", || open.state.close_vault());
    hang.set(false);
}

#[test]
fn a_hung_drop_does_not_hold_up_the_window() {
    let (open, hang) = hung_drop("drop-window");
    held_up_by("the window", || close_the_window(&open));
    hang.set(false);
}

#[test]
fn a_hung_drop_does_not_hold_up_a_vault_switch() {
    let (open, hang) = hung_drop("drop-switch");
    held_up_by("the switch", || switch_elsewhere(&open));
    hang.set(false);
}

/// The return does not start a second writer beside the one still being dropped.
#[test]
fn a_return_during_a_hung_drop_waits_for_it() {
    let (open, hang) = hung_drop("drop-return");
    open.move_back();
    wait_until("the return", || open.folder().is_none());
    let waiting = IndexState::Opening {
        reason: Some(OpeningReason::PreviousIndexStillClosing),
    };
    std::thread::sleep(EVERY * 6);
    assert_eq!(open.state.index_status().state, waiting);
    hang.set(false);
    open.ready();
}

#[test]
fn a_rebuild_is_refused_while_the_folder_is_lost() {
    let open = Open::quick("rebuild");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    assert!(matches!(
        open.state.rebuild_index(),
        Err(IpcError::Io {
            cause: Some(IoCause::VaultFolderMissing),
            ..
        })
    ));
    assert!(!open.root.exists());

    std::fs::create_dir_all(&open.root).expect("stranger");
    open.lost(VaultFolderProblem::NotRecognised { seen: 1 });
    assert!(matches!(
        open.state.rebuild_index(),
        Err(IpcError::Io {
            cause: Some(IoCause::VaultFolderNotRecognised),
            ..
        })
    ));
    assert!(!open.root.join(".serat").exists());
}

/// The background check of an index left unclean waits out the loss.
#[test]
fn the_index_check_waits_while_the_folder_is_lost() {
    let dir = Open::fixture("check");
    // An unclean index: a copy taken while a vault has it open.
    let first = Open::in_dir(dir, OpenHooks::default(), |state| state);
    let marker = first.root.join(".serat");
    let kept = first.dir.join("unclean");
    std::fs::create_dir_all(&kept).expect("kept");
    for entry in std::fs::read_dir(&marker).expect(".serat") {
        let entry = entry.expect("entry");
        if entry.file_name().to_string_lossy().starts_with("index.db") {
            std::fs::copy(entry.path(), kept.join(entry.file_name())).expect("copy");
        }
    }
    first.state.close_vault();
    for entry in std::fs::read_dir(&kept).expect("kept") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), marker.join(entry.file_name())).expect("restore");
    }

    let idle = Duration::from_secs(5);
    let open = Open::in_dir(
        first.dir,
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(30))),
            ..OpenHooks::default()
        },
        move |state| state.with_check_timing(idle, Duration::ZERO),
    );
    // Long enough for the catch-up to ask for the check, well within its wait for quiet.
    std::thread::sleep(Duration::from_secs(1));
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::thread::sleep(idle + Duration::from_secs(2));
    assert_eq!(open.state.index_checks_run(), 0, "checked a lost folder");

    open.move_back();
    open.back();
    wait_until("the check", || open.state.index_checks_run() > 0);
}

/// Rule 5: the drive is back and no check has seen it yet. A save repeated then is
/// refused, and the question gets no change to merge.
#[test]
fn a_question_before_the_return_is_seen_is_not_answered_with_a_change() {
    let hang = Hang::default();
    let open = Open::new(
        "unseen",
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(60))),
            folder_probe: Some(hang.hook()),
            ..OpenHooks::default()
        },
    );
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    let checks = hang.reached.load(Ordering::SeqCst);
    hang.set(true);
    wait_until("the held check", || {
        hang.reached.load(Ordering::SeqCst) > checks
    });
    std::fs::write(open.away().join(NOTE), "six\n").expect("changed while away");
    open.move_back();
    assert_eq!(open.folder(), Some(VaultFolderProblem::Missing));

    assert!(matches!(
        open.save(&base, "two"),
        Err(IpcError::StaleHash { .. })
    ));
    let answer = open.state.request_external_diff(&buffer(&base));
    assert!(
        matches!(answer, Err(IpcError::StaleHash { .. })),
        "{answer:?}"
    );
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    hang.set(false);
    open.back();
}

/// Rule 5, *Take theirs* without an edit: serat-app hears nothing of it, and the next
/// change is still announced, against the text that was taken.
#[test]
fn a_change_after_take_theirs_is_announced_against_the_text_taken() {
    let open = Open::quick("theirs");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::write(open.away().join(NOTE), "two\n").expect("changed while away");
    open.forget_token();
    open.move_back();
    open.back();
    let Err(IpcError::StaleHash {
        current_hash: taken,
        ..
    }) = open.state.request_external_diff(&buffer(&base))
    else {
        panic!("not asked about");
    };

    std::fs::write(open.root.join(NOTE), "ten\n").expect("outside change");
    wait_until("the outside change", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Changed { base_hash, .. } if *base_hash == taken))
    });
    // The pane's first base keeps its mark: a pane that did not take the text is asked.
    assert!(matches!(
        open.state.request_external_diff(&buffer(&base)),
        Err(IpcError::StaleHash { .. })
    ));
}

/// Rule 4: the same folder with this session's token is the same drive, and what changed
/// elsewhere is merged as ever.
#[test]
fn a_return_with_the_token_merges_a_change_made_elsewhere() {
    let open = Open::quick("same-token");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::write(open.away().join(NOTE), "six\n").expect("changed while away");
    open.move_back();
    open.back();
    wait_until("the change", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Changed { base_hash, .. } if *base_hash == base))
    });
}

/// A `.serat` that links to itself: the token can be neither found nor missed.
fn make_the_token_unreadable(folder: &Path) {
    std::fs::rename(folder.join(".serat"), folder.with_extension("serat")).expect("aside");
    std::os::unix::fs::symlink(".serat", folder.join(".serat")).expect("loop");
}

#[test]
fn a_return_where_the_token_cannot_be_looked_for_asks() {
    let open = Open::quick("unreadable");
    let base = open.pane();
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::write(open.away().join(NOTE), "six\n").expect("changed while away");
    make_the_token_unreadable(&open.away());
    open.move_back();
    wait_until("the return", || open.folder().is_none());

    assert!(matches!(
        open.state.request_external_diff(&buffer(&base)),
        Err(IpcError::StaleHash { .. })
    ));
    assert!(open.changes().is_empty(), "{:?}", open.changes());
}

/// Rule 4: another identity and a look that failed is neither back nor a stranger.
#[test]
fn another_folder_whose_token_cannot_be_looked_for_is_not_concluded() {
    let open = Open::quick("unreadable-other");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::create_dir_all(open.dir.join("copy")).expect("copy");
    std::os::unix::fs::symlink(".serat", open.dir.join("copy/.serat")).expect("loop");
    std::fs::rename(open.dir.join("copy"), &open.root).expect("in place");

    std::thread::sleep(EVERY * 10);
    assert_eq!(open.folder(), Some(VaultFolderProblem::Missing));
}

/// Rule 4: a return writes the token again, with no save to wake its thread.
#[test]
fn a_return_without_the_token_writes_it_again() {
    let open = Open::quick("wake");
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    open.forget_token();
    open.move_back();
    open.back();
    // The thread pauses 30 s from one look to the next.
    wait_until("the token", || token_there(&open.root));
}

/// Rule 1: while the folder is lost no new note and no new folder is made, whatever is at
/// the path by then.
fn nothing_new_is_made_in(name: &str, problem: VaultFolderProblem, cause: IoCause) {
    let hang = Hang::default();
    let open = Open::new(
        name,
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(60))),
            folder_probe: Some(hang.hook()),
            ..OpenHooks::default()
        },
    );
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    if problem != VaultFolderProblem::Missing {
        std::fs::create_dir_all(&open.root).expect("stranger");
        open.lost(problem);
    }
    let checks = hang.reached.load(Ordering::SeqCst);
    hang.set(true);
    wait_until("the held check", || {
        hang.reached.load(Ordering::SeqCst) > checks
    });
    // The folder is back, and no check has seen it.
    if problem != VaultFolderProblem::Missing {
        std::fs::remove_dir(&open.root).expect("stranger goes");
    }
    open.move_back();
    assert_eq!(open.folder(), Some(problem));

    let note = open.state.write_file(WriteFileArgs {
        path: "new.md".into(),
        text: "new\n".into(),
        base_hash: None,
    });
    assert!(
        matches!(note, Err(IpcError::Io { cause: Some(c), .. }) if c == cause),
        "{note:?}"
    );
    let folder = open
        .state
        .create_folder(CreateFolderArgs { path: "new".into() });
    assert!(
        matches!(folder, Err(IpcError::Io { cause: Some(c), .. }) if c == cause),
        "{folder:?}"
    );
    assert!(!open.root.join("new.md").exists() && !open.root.join("new").exists());
    hang.set(false);
    open.back();
}

#[test]
fn nothing_new_is_made_while_the_folder_is_missing() {
    nothing_new_is_made_in(
        "new-missing",
        VaultFolderProblem::Missing,
        IoCause::VaultFolderMissing,
    );
}

#[test]
fn nothing_new_is_made_while_the_folder_is_not_recognised() {
    nothing_new_is_made_in(
        "new-stranger",
        VaultFolderProblem::NotRecognised { seen: 1 },
        IoCause::VaultFolderNotRecognised,
    );
}

/// An opener that fails, so that there is something to try again.
struct NoIndex;

impl IndexOpen for NoIndex {
    fn open(&mut self, _root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
        publish(IndexState::Unavailable {
            message: "no index".to_owned(),
            path: dir.display().to_string(),
        });
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        None
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        let _ = observer;
    }

    fn expect_folder(&mut self, vault: Arc<serat_vault::Vault>) {
        let _ = vault;
    }
}

/// A vault with one proof, here no identity at the opening, which has had a `.serat/`.
fn one_proof(name: &str, hang: &Hang, open: impl FnOnce(&AppState, String) -> String) -> Open {
    let dir = Open::fixture(name);
    std::fs::create_dir(dir.join("vault/.serat")).expect(".serat");
    let root = dir.join("vault");
    let state = Arc::new(
        AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_open_hooks(OpenHooks {
            no_identity: true,
            folder_timing: Some((EVERY, Duration::from_secs(60))),
            folder_probe: Some(hang.hook()),
            ..OpenHooks::default()
        }),
    );
    let vault_id = open(&state, root.display().to_string());
    Open {
        dir,
        root,
        state,
        vault_id,
        changes: Arc::default(),
    }
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).expect("dir").next().is_none()
}

/// Rule 1: a vault with one proof whose folder comes back empty is not recognised, and
/// nothing is made in it.
#[test]
fn an_empty_folder_in_place_of_a_one_proof_vault_is_not_it() {
    let hang = Hang::default();
    let open = one_proof("one-proof", &hang, |state, root| {
        state
            .open_vault(OpenVaultArgs { root })
            .expect("open")
            .vault_id
    });
    open.ready();

    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    std::fs::create_dir(&open.root).expect("the mount point");
    open.lost(VaultFolderProblem::NotRecognised { seen: 1 });
    std::thread::sleep(EVERY * 10);
    assert!(is_empty(&open.root));

    std::fs::remove_dir(&open.root).expect("the mount point goes");
    open.move_back();
    open.back();
}

/// The same before any check has noticed: a try makes no index there.
#[test]
fn a_try_makes_no_index_in_an_empty_folder() {
    let hang = Hang::default();
    let open = one_proof("one-proof-try", &hang, |state, root| {
        state
            .open_vault_with(OpenVaultArgs { root }, NoIndex)
            .expect("open")
            .vault_id
    });
    let why = || match open.state.index_status().state {
        IndexState::Unavailable { message, .. } => Some(message),
        _ => None,
    };
    wait_until("no index", || why().is_some());

    let checks = hang.reached.load(Ordering::SeqCst);
    hang.set(true);
    wait_until("the held check", || {
        hang.reached.load(Ordering::SeqCst) > checks
    });
    open.move_away();
    std::fs::create_dir(&open.root).expect("the mount point");
    open.try_again().expect("try");
    wait_until("the try ends", || {
        why().is_some_and(|message| message != "no index")
            || matches!(open.state.index_status().state, IndexState::Ready { .. })
    });
    assert!(
        is_empty(&open.root),
        "something was made in the empty folder"
    );
    assert!(why().is_some(), "{:?}", open.state.index_status().state);
    hang.set(false);
}

fn refused_for_no_note(answer: Result<bool, IpcError>) {
    assert!(
        matches!(
            answer,
            Err(IpcError::Io {
                cause: Some(IoCause::NoNoteToCheck),
                ..
            })
        ),
        "{answer:?}"
    );
}

/// Rule 6: a copy the user vouches for is used, and saved to.
#[test]
fn an_accepted_copy_is_used_and_saved_to() {
    let open = Open::quick("accept");
    let base = open.pane();
    let seen = open.stranger(&[(NOTE, "one\n")]);
    assert!(open.accept(seen, &[NOTE]).expect("accept"));
    open.back();
    open.save(&base, "two").expect("save");
    assert_eq!(
        std::fs::read_to_string(open.root.join(NOTE)).expect("note"),
        "two\n"
    );
    wait_until("a token", || token_there(&open.root));
    std::thread::sleep(EVERY * 6);
    assert_eq!(open.folder(), None);
}

#[test]
fn a_folder_without_the_open_note_is_not_accepted() {
    let open = Open::quick("accept-empty");
    open.pane();
    let seen = open.stranger(&[]);
    let answer = open.accept(seen, &[]);
    assert!(
        matches!(answer, Err(IpcError::NotFound { ref path }) if path == NOTE),
        "{answer:?}"
    );
    assert!(is_empty(&open.root));
    assert_eq!(
        open.folder(),
        Some(VaultFolderProblem::NotRecognised { seen })
    );
}

/// A note only the page knows of is looked for too.
#[test]
fn a_note_the_page_names_is_looked_for() {
    let open = Open::quick("accept-named");
    let seen = open.stranger(&[(NOTE, "one\n")]);
    let answer = open.accept(seen, &[NOTE, "b.md"]);
    assert!(
        matches!(answer, Err(IpcError::NotFound { ref path }) if path == "b.md"),
        "{answer:?}"
    );
    // A disk that answers with an error says so in its own words.
    let answer = open.accept(seen, &[&format!("{}.md", "n".repeat(300))]);
    assert!(
        matches!(answer, Err(IpcError::Io { cause: None, .. })),
        "{answer:?}"
    );
    assert!(open.accept(seen, &[NOTE]).expect("accept"));
    open.back();
}

#[test]
fn with_no_note_to_look_for_nothing_is_accepted() {
    let open = Open::quick("accept-none");
    let seen = open.stranger(&[(NOTE, "one\n")]);
    refused_for_no_note(open.accept(seen, &[]));
    assert!(!open.root.join(".serat").exists());
}

#[test]
fn a_note_deleted_before_the_loss_is_not_one_to_look_for() {
    let open = Open::quick("accept-deleted");
    open.pane();
    std::fs::remove_file(open.root.join(NOTE)).expect("delete");
    wait_until("the deletion", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Deleted { .. }))
    });
    let seen = open.stranger(&[]);
    refused_for_no_note(open.accept(seen, &[]));
}

/// The press accepts the folder the user was shown, and no later one.
#[test]
fn an_old_number_accepts_nothing() {
    let open = Open::quick("accept-old");
    let seen = open.stranger(&[(NOTE, "one\n")]);
    assert!(!open.accept(seen + 1, &[NOTE]).expect("a later number"));
    assert!(matches!(
        open.state.accept_vault_folder(&AcceptVaultFolderArgs {
            vault_id: "v0".into(),
            seen,
            open_notes: vec![NOTE.into()],
        }),
        Err(IpcError::VaultNotFound { .. })
    ));
    std::fs::remove_dir_all(&open.root).expect("the stranger goes");
    open.move_back();
    open.back();
    assert!(!open.accept(seen, &[NOTE]).expect("after the return"));
}

/// A swap between the look for the notes and the acceptance.
#[test]
fn a_folder_swapped_while_it_is_accepted_is_left_alone() {
    type Swap = Option<Box<dyn Fn() + Send>>;
    let swap: Arc<Mutex<Swap>> = Arc::default();
    let hook = Arc::clone(&swap);
    let open = Open::new(
        "accept-swap",
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(30))),
            before_accept: Some(Arc::new(move || {
                if let Some(swap) = hook.lock().expect("swap").take() {
                    swap();
                }
            })),
            ..OpenHooks::default()
        },
    );
    let seen = open.stranger(&[(NOTE, "one\n")]);
    let (root, aside) = (open.root.clone(), open.dir.join("looked-at"));
    *swap.lock().expect("swap") = Some(Box::new(move || {
        std::fs::rename(&root, &aside).expect("aside");
        std::fs::create_dir(&root).expect("empty");
    }));
    assert!(!open.accept(seen, &[NOTE]).expect("swapped"));
    wait_until("the new number", || {
        open.folder() == Some(VaultFolderProblem::NotRecognised { seen: seen + 1 })
    });
    assert!(is_empty(&open.root));
}

/// Open a note, have another folder with other text at the path, and accept that one.
fn accepted_with_other_text(name: &str) -> (Open, String, String) {
    let open = Open::quick(name);
    let base = open.pane();
    let seen = open.stranger(&[(NOTE, "six\n")]);
    assert!(open.accept(seen, &[NOTE]).expect("accept"));
    open.back();
    std::thread::sleep(EVERY * 6);
    assert!(open.changes().is_empty(), "{:?}", open.changes());
    assert!(matches!(
        open.save(&base, "my!"),
        Err(IpcError::StaleHash { .. })
    ));
    let Err(IpcError::StaleHash { current_hash, .. }) =
        open.state.request_external_diff(&buffer(&base))
    else {
        panic!("not a conflict");
    };
    assert_eq!(
        std::fs::read_to_string(open.root.join(NOTE)).expect("note"),
        "six\n"
    );
    (open, base, current_hash)
}

fn a_later_change_is_merged(open: &Open, base: &str) {
    std::fs::write(open.root.join(NOTE), "ten\n").expect("outside change");
    wait_until("the outside change", || {
        open.changes()
            .iter()
            .any(|c| matches!(c, ExternalChange::Changed { base_hash, .. } if base_hash == base))
    });
}

#[test]
fn other_text_in_an_accepted_folder_is_asked_about_and_take_theirs_ends_it() {
    let (open, _, theirs) = accepted_with_other_text("accept-theirs");
    a_later_change_is_merged(&open, &theirs);
}

#[test]
fn keep_mine_in_an_accepted_folder_ends_the_conflict() {
    let (open, base, theirs) = accepted_with_other_text("accept-mine");
    let patches = open
        .state
        .rebase_buffer(&RebaseBufferArgs {
            path: NOTE.into(),
            disk_hash: theirs.clone(),
            buffer: "my!\n".into(),
        })
        .expect("keep mine");
    let saved = open
        .state
        .save_patch(&SavePatchArgs {
            path: NOTE.into(),
            base_hash: theirs,
            patches,
        })
        .expect("save")
        .hash;
    assert_ne!(saved, base);
    a_later_change_is_merged(&open, &saved);
}

/// #399: no note under a folder that is ignored, as for a new folder. One under
/// `.serat/` would make an empty mount point pass as the vault. The watch never looks.
#[test]
fn no_note_is_written_under_an_ignored_folder() {
    let hour = Duration::from_secs(3600);
    let open = Open::new(
        "ignored",
        OpenHooks {
            folder_timing: Some((hour, hour)),
            ..OpenHooks::default()
        },
    );
    let write = |path: &str| {
        open.state.write_file(WriteFileArgs {
            path: path.into(),
            text: "x".into(),
            base_hash: None,
        })
    };
    for path in [".serat/x.md", ".SERAT/x.md", "a/.obsidian/x.md"] {
        let answer = write(path);
        assert!(
            matches!(answer, Err(IpcError::NotWritable { .. })),
            "{path}: {answer:?}"
        );
    }
    open.move_away();
    std::fs::create_dir(&open.root).expect("the mount point");
    write(".serat/x.md").expect_err("refused");
    assert!(is_empty(&open.root));
}

struct Counted(Arc<AtomicUsize>);

impl IndexOpen for Counted {
    fn open(&mut self, _root: &Path, _dir: &Path, _publish: &dyn Fn(IndexState)) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        None
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        let _ = observer;
    }

    fn expect_folder(&mut self, vault: Arc<serat_vault::Vault>) {
        let _ = vault;
    }
}

/// #399: *Try again* pressed during a return starts no second restart.
#[test]
fn a_try_during_a_return_starts_nothing_of_its_own() {
    let reached = Arc::new(AtomicUsize::new(0));
    let hook = Arc::clone(&reached);
    let open = Open::new(
        "try-in-return",
        OpenHooks {
            folder_timing: Some((EVERY, Duration::from_secs(30))),
            folder_restart: Some(Arc::new(move || {
                hook.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_secs(1));
            })),
            ..OpenHooks::default()
        },
    );
    open.move_away();
    open.lost(VaultFolderProblem::Missing);
    open.move_back();
    wait_until("the return", || reached.load(Ordering::SeqCst) > 0);
    let opens = Arc::new(AtomicUsize::new(0));
    open.state
        .retry_index_with(
            &RetryIndexArgs {
                vault_id: open.vault_id.clone(),
            },
            Counted(Arc::clone(&opens)),
        )
        .expect("try");
    open.ready();
    std::thread::sleep(EVERY * 4);
    assert_eq!(opens.load(Ordering::SeqCst), 0);
}
