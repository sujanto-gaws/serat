//! The vault's folder goes away and comes back under an open vault (task #399;
//! NFR-REL-01, FR-VLT-04, FR-VLT-01; architecture §3.4, *When the vault folder goes away
//! while the vault is open*, rules 2 to 6). Rule 1's tests are `root_lost_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cli::Boot;
use crate::ipc::{
    ExternalChange, IndexState, IoCause, IpcError, NoteBufferArgs, OpenVaultArgs, Patch, Pos,
    ReadFileArgs, RetryIndexArgs, SavePatchArgs, TreeMessage, VaultFolderProblem,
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
    state: AppState,
    vault_id: String,
    changes: Arc<Mutex<Vec<ExternalChange>>>,
}

impl Open {
    fn new(name: &str, hooks: OpenHooks) -> Self {
        let dir =
            crate::test_temp_dir().join(format!("serat-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("vault");
        std::fs::create_dir_all(&root).expect("fixture");
        std::fs::write(root.join(NOTE), "one\n").expect("fixture");
        let dir = crate::TestDir::new(dir);
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_open_hooks(hooks);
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
        Err(IpcError::Io { cause: None, .. })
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
