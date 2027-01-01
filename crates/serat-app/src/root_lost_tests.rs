//! The vault's folder goes away while the vault is open (task #399; NFR-REL-01,
//! FR-VLT-04; architecture §3.4, *When the vault folder goes away while the vault is
//! open*, rule 1): nothing is written in its place, and nothing is answered as saved.
//!
//! The test with a real mount is `crates/serat-vault/tests/root_lost_mount.rs`: it runs
//! other programs, which this test binary may not (#189).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::cli::Boot;
use crate::ipc::{
    CreateFolderArgs, FileWritten, IndexState, IpcError, OpenVaultArgs, Patch, Pos, ReadFileArgs,
    SavePatchArgs, WriteFileArgs,
};
use crate::settings::Settings;
use crate::startup::Startup;
use crate::state::AppState;

const NOTE: &str = "notes/a.md";

/// An open vault with one note, read as an editor reads it, and then moved away.
struct Lost {
    _dir: crate::TestDir,
    state: AppState,
    /// Where the vault was opened.
    root: PathBuf,
    base: String,
}

fn open(root: &Path) -> AppState {
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO);
    state
        .open_vault(OpenVaultArgs {
            root: root.display().to_string(),
        })
        .expect("open");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !matches!(state.index_status().state, IndexState::Ready { .. }) {
        assert!(Instant::now() < deadline, "not Ready");
        std::thread::sleep(Duration::from_millis(20));
    }
    state
}

fn scratch(name: &str) -> crate::TestDir {
    let dir = crate::test_temp_dir().join(format!("serat-rootlost-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    crate::TestDir::new(dir)
}

fn put(root: &Path, text: &str) {
    std::fs::create_dir_all(root.join("notes")).expect("fixture");
    std::fs::write(root.join(NOTE), text).expect("fixture");
}

fn lost(name: &str) -> Lost {
    let dir = scratch(name);
    let root = dir.join("vault");
    put(&root, "old\n");
    let state = open(&root);
    let base = state
        .read_file(ReadFileArgs { path: NOTE.into() })
        .expect("read")
        .hash;
    std::fs::rename(&root, dir.join("away")).expect("move the vault");
    Lost {
        _dir: dir,
        state,
        root,
        base,
    }
}

fn save_patch(state: &AppState, base: &str) -> Result<FileWritten, IpcError> {
    let at = |col| Pos { line: 0, col };
    state.save_patch(&SavePatchArgs {
        path: NOTE.into(),
        base_hash: base.into(),
        patches: vec![Patch {
            from: at(0),
            to: at(3),
            insert: "new".into(),
        }],
    })
}

fn write_file(state: &AppState, base: Option<&str>) -> Result<FileWritten, IpcError> {
    state.write_file(WriteFileArgs {
        path: NOTE.into(),
        text: "new\n".into(),
        base_hash: base.map(str::to_owned),
    })
}

fn refused<T: std::fmt::Debug>(answer: &Result<T, IpcError>) {
    assert!(matches!(answer, Err(IpcError::Io { .. })), "{answer:?}");
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).expect("dir").next().is_none()
}

/// The open vault gets its session token, so that a drive which comes back under
/// another device number is still known (rule 4).
#[test]
fn an_open_vault_has_its_token() {
    let dir = scratch("token");
    let root = dir.join("vault");
    put(&root, "old\n");
    let _state = open(&root);
    let token = || {
        std::fs::read_dir(root.join(".serat"))
            .expect(".serat")
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("session-"))
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while !token() {
        assert!(Instant::now() < deadline, "no token");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_save_while_the_folder_is_missing_says_the_folder_is_not_there() {
    let lost = lost("missing");
    refused(&save_patch(&lost.state, &lost.base));
    refused(&write_file(&lost.state, Some(&lost.base)));
}

#[test]
fn a_new_file_is_not_written_where_the_folder_was() {
    let lost = lost("missing-new");
    let answer = write_file(&lost.state, None);
    assert!(!lost.root.exists(), "{answer:?}");
    refused(&answer);
}

#[test]
fn nothing_is_written_into_an_empty_folder_in_its_place() {
    let lost = lost("empty");
    std::fs::create_dir(&lost.root).expect("empty folder");
    let folder = lost
        .state
        .create_folder(CreateFolderArgs { path: "new".into() });
    let answer = write_file(&lost.state, None);
    assert!(is_empty(&lost.root), "{folder:?} {answer:?}");
    refused(&folder);
    refused(&answer);
}

#[test]
fn another_folders_note_is_not_offered_as_a_conflict() {
    let lost = lost("stranger");
    put(&lost.root, "stranger\n");
    refused(&save_patch(&lost.state, &lost.base));
    refused(&write_file(&lost.state, Some(&lost.base)));
}

#[test]
fn an_identical_copy_in_its_place_is_not_saved_into() {
    for whole in [false, true] {
        let lost = lost(if whole { "copy-whole" } else { "copy-patch" });
        put(&lost.root, "old\n");
        let answer = if whole {
            write_file(&lost.state, Some(&lost.base))
        } else {
            save_patch(&lost.state, &lost.base)
        };
        let copy = std::fs::read_to_string(lost.root.join(NOTE)).expect("copy");
        assert_eq!(copy, "old\n", "{answer:?}");
        refused(&answer);
    }
}
