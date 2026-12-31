//! The vault's folder goes away while the vault is open (task #399; NFR-REL-01,
//! FR-VLT-04; architecture 3.4). Each test states what should happen and **fails
//! today**, so each is ignored until the task that fixes it takes the mark off.
//!
//! `cargo test -p serat-app --lib root_lost -- --ignored`
//!
//! The mount test also needs root and a mount namespace of its own:
//! `SERAT_ROOTLOST_MOUNT=1 unshare -m <test binary> root_lost --ignored`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::AppState;
use crate::cli::Boot;
use crate::ipc::{
    CreateFolderArgs, FileWritten, IndexState, IpcError, OpenVaultArgs, Patch, Pos, ReadFileArgs,
    SavePatchArgs, WriteFileArgs,
};
use crate::settings::Settings;
use crate::startup::Startup;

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

#[test]
#[ignore = "#399: answers NotFound, as if the note were deleted"]
fn a_save_while_the_folder_is_missing_says_the_folder_is_not_there() {
    let lost = lost("missing");
    refused(&save_patch(&lost.state, &lost.base));
    refused(&write_file(&lost.state, Some(&lost.base)));
}

#[test]
#[ignore = "#399: makes the folders again, writes the note and answers saved"]
fn a_new_file_is_not_written_where_the_folder_was() {
    let lost = lost("missing-new");
    let answer = write_file(&lost.state, None);
    assert!(!lost.root.exists(), "{answer:?}");
    refused(&answer);
}

#[test]
#[ignore = "#399: writes into the empty folder and answers saved"]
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
#[ignore = "#399: answers a conflict with a note that is not the vault's"]
fn another_folders_note_is_not_offered_as_a_conflict() {
    let lost = lost("stranger");
    put(&lost.root, "stranger\n");
    refused(&save_patch(&lost.state, &lost.base));
    refused(&write_file(&lost.state, Some(&lost.base)));
}

#[test]
#[ignore = "#399: saves into the copy and answers saved; the vault keeps the old text"]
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

/// A real filesystem, taken off the folder while the vault is open. The unmount is lazy
/// (the open index holds the drive), so the drive itself lives on: this shows where a
/// write by path goes, not what a pulled drive does to open files.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "#399: writes into the mount point; needs root and `unshare -m`"]
fn nothing_is_written_into_the_mount_point_of_a_drive_that_went() {
    assert!(
        std::env::var_os("SERAT_ROOTLOST_MOUNT").is_some(),
        "run under `unshare -m` with SERAT_ROOTLOST_MOUNT=1"
    );
    let run = |program: &str, args: &[&str]| {
        let status = std::process::Command::new(program)
            .args(args)
            .status()
            .expect(program);
        assert!(status.success(), "{program} {args:?}");
    };
    let dir = scratch("mount");
    let root = dir.join("vault");
    std::fs::create_dir(&root).expect("mount point");
    let at = root.display().to_string();
    let image = dir.join("drive.img").display().to_string();
    run("truncate", &["-s", "32M", &image]);
    run("mkfs.ext4", &["-q", &image]);
    run("mount", &["-o", "loop", &image, &at]);
    put(&root, "old\n");
    let state = open(&root);
    run("umount", &["-l", &at]);
    let answer = write_file(&state, None);
    assert!(is_empty(&root), "{answer:?}");
    refused(&answer);
}
