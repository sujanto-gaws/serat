//! Online-only files are never read unless the user opens one (ADR-0018; FR-VLT-12,
//! NFR-REL-01). The locality answer is injected, so the rule runs on Linux too.

// Test code reads its own fixtures (ADR-0018 C1).
#![allow(clippy::disallowed_methods)]

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serat_core::{NoteKind, VaultError, VaultPath};

use crate::{ENTRY_STATS, Edit, Expect, IGNORE_FILE, Position, Vault};

fn path(raw: &str) -> VaultPath {
    VaultPath::new(raw).expect("path")
}

/// A vault holding `files`, all of them online-only.
fn online_only(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Vault) {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, bytes) in files {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().expect("parent")).expect("mkdir");
        fs::write(target, bytes).expect("write");
    }
    let vault = Vault::open(dir.path())
        .expect("open")
        .with_not_local(|_| true);
    (dir, vault)
}

#[test]
fn a_not_local_file_is_listed_by_the_walk_and_refused_by_read_without_an_open() {
    let (_dir, vault) = online_only(&[("a/n.md", b"# N\n"), ("a/x.pdf", b"%PDF")]);
    let entries = vault.walk().expect("walk");
    assert_eq!(entries.len(), 2);
    for (entry, kind) in entries.iter().zip([NoteKind::Note, NoteKind::Asset]) {
        assert_eq!(entry.local, Some(false));
        let refused = vault.read(&entry.path).expect_err("refused");
        assert_eq!(
            refused,
            VaultError::NotLocal {
                path: entry.path.to_string(),
                note_kind: kind,
                size: entry.size,
                mtime_ms: entry.mtime_ms,
            }
        );
    }
    assert_eq!(vault.byte_opens(), 0, "a refusal opens nothing");
}

#[test]
fn only_an_explicit_open_reads_a_not_local_file() {
    let (_dir, vault) = online_only(&[("n.md", b"# N\n")]);
    let n = path("n.md");
    assert!(matches!(
        vault.read_if_changed(&n, None),
        Err(VaultError::NotLocal { .. })
    ));
    assert_eq!(vault.byte_opens(), 0);
    assert_eq!(vault.read_hydrating(&n).expect("read").bytes, b"# N\n");
    vault
        .hydrate_with(&n, |_| std::ops::ControlFlow::Continue(()))
        .expect("hydrate");
    assert_eq!(vault.byte_opens(), 2);
    assert!(matches!(
        vault.read_hydrating(&path(".Serat/index.db")),
        Err(VaultError::PathEscapesVault { .. })
    ));
}

#[test]
fn write_atomic_against_a_not_local_target_is_stale_and_reads_nothing() {
    let (dir, vault) = online_only(&[("n.md", b"theirs")]);
    for expect in [Expect::Absent, Expect::Hash(crate::hash_bytes(b"theirs"))] {
        let refused = vault.write_atomic_if(&path("n.md"), expect, b"mine");
        assert!(
            matches!(&refused, Err(VaultError::StaleHash { found, .. }) if found.is_empty()),
            "{refused:?}"
        );
    }
    assert_eq!(vault.byte_opens(), 0);
    assert_eq!(fs::read(dir.path().join("n.md")).unwrap(), b"theirs");
}

#[test]
fn an_online_only_gitignore_is_never_replaced() {
    let (dir, vault) = online_only(&[(".gitignore", b"target\n")]);
    let refused = vault.append_gitignore_entry();
    assert!(
        matches!(refused, Err(VaultError::NotLocal { .. })),
        "{refused:?}"
    );
    assert_eq!(vault.byte_opens(), 0);
    assert_eq!(
        fs::read(dir.path().join(".gitignore")).unwrap(),
        b"target\n"
    );
}

#[test]
fn an_online_only_ignore_file_is_no_patterns_and_is_not_read() {
    let (_dir, vault) = online_only(&[(IGNORE_FILE, b"skip/\n"), ("skip/n.md", b"x")]);
    vault.reload_ignore_file();
    let opens = vault.byte_opens();
    vault.reload_ignore_file();
    assert_eq!(vault.byte_opens(), opens);
    assert_eq!(vault.walk().expect("walk").len(), 1);
}

#[test]
fn only_the_metadata_tree_walk_reports_locality() {
    let (_dir, vault) = online_only(&[("n.md", b"x")]);
    let mut seen = Vec::new();
    vault
        .walk_tree_with_metadata("", |_, entries| seen.extend(entries))
        .expect("walk");
    assert_eq!(seen[0].local, Some(false));
    seen.clear();
    vault
        .walk_tree("", |_, entries| seen.extend(entries))
        .expect("walk");
    assert_eq!(seen[0].local, None);
    assert_eq!(vault.byte_opens(), 0);
}

/// The file is freed between the stat and the open: the handle's metadata refuses it
/// before any byte is read (ADR-0018 item 4).
#[test]
fn a_file_freed_after_the_first_check_is_refused_on_the_opened_handle() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("n.md"), b"x").expect("write");
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&checks);
    let vault = Vault::open(dir.path())
        .expect("open")
        .with_not_local(move |_| seen.fetch_add(1, Ordering::SeqCst) > 0);
    assert!(matches!(
        vault.read(&path("n.md")),
        Err(VaultError::NotLocal { .. })
    ));
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(vault.byte_opens(), 1, "opened, then refused");
}

#[test]
fn the_no_index_tree_walk_takes_no_stat_and_reports_local_unknown() {
    let (_dir, vault) = online_only(&[("a/n.md", b"x")]);
    let stats = || ENTRY_STATS.with(std::cell::Cell::get);
    let before = stats();
    let mut seen = Vec::new();
    vault
        .walk_tree("", |_, entries| seen.extend(entries))
        .expect("walk");
    assert_eq!(stats(), before);
    assert!(seen.iter().all(|entry| entry.local.is_none()));
    vault.walk_tree_with_metadata("", |_, _| {}).expect("walk");
    assert!(stats() > before, "the counter is on the metadata arm");
}

/// Evidence, not the control (that is clippy's `disallowed-methods`): each place this
/// crate reads a file's bytes, in both modes.
#[test]
fn every_byte_read_goes_through_the_gate() {
    let (_dir, vault) = online_only(&[
        ("n.md", b"one\n"),
        (IGNORE_FILE, b"skip/\n"),
        (".gitignore", b"target\n"),
    ]);
    let n = path("n.md");
    let base = crate::hash_bytes(b"one\n");
    // `Vault::open` read the ignore file before the seam marked it.
    let at_open = vault.byte_opens();
    let opened = || vault.byte_opens() - at_open;
    // `Hydrate::No`: the ignore file, `read`, the expect check, `.gitignore`.
    vault.reload_ignore_file();
    assert!(vault.read(&n).is_err());
    assert!(
        vault
            .write_atomic_if(&n, Expect::Hash(base), b"two\n")
            .is_err()
    );
    assert!(vault.append_gitignore_entry().is_err());
    assert_eq!(opened(), 0);
    // `Hydrate::Yes`: `read_hydrating`, the diff, the save's base read and re-read.
    vault.read_hydrating(&n).expect("read");
    assert_eq!(opened(), 1);
    vault.diff_against_disk(&n, base, "one\n").expect("diff");
    assert_eq!(opened(), 2);
    vault.write_patch(&n, base, &[]).expect("save");
    assert_eq!(opened(), 4);
}

#[test]
fn a_save_on_a_not_local_note_downloads_it_and_patches_only_the_range() {
    let (dir, vault) = online_only(&[("n.md", b"one\ntwo\n")]);
    let edit = Edit {
        from: Position { line: 1, col: 0 },
        to: Position { line: 1, col: 3 },
        insert: "2".to_owned(),
    };
    vault
        .write_patch(&path("n.md"), crate::hash_bytes(b"one\ntwo\n"), &[edit])
        .expect("save");
    assert_eq!(fs::read(dir.path().join("n.md")).unwrap(), b"one\n2\n");
}

#[test]
fn a_diff_against_a_not_local_note_reads_the_bytes_on_disk() {
    let (_dir, vault) = online_only(&[("n.md", b"theirs\n")]);
    let n = path("n.md");
    let stale = crate::hash_bytes(b"mine\n");
    let (hash, _) = vault
        .diff_against_disk(&n, stale, "mine\n")
        .expect("diff")
        .expect("changed");
    assert_eq!(hash, crate::hash_bytes(b"theirs\n"));
    assert_eq!(vault.byte_opens(), 1);
}

/// Linux has no signal (ADR-0018 item 1): without the seam every file is read.
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn without_a_signal_the_gate_reads() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("n.md"), b"x").expect("write");
    let vault = Vault::open(dir.path()).expect("open");
    assert_eq!(vault.walk().expect("walk")[0].local, None);
    assert_eq!(vault.read(&path("n.md")).expect("read").bytes, b"x");
}

/// The real predicate, on a file carrying an attribute OneDrive uses (#134, #143).
/// `OFFLINE` is the one of the three a test can set; the recall bits are the cloud
/// filter's, and the run against a real placeholder is `windows_vault.rs` (#77).
#[cfg(windows)]
#[test]
fn a_file_with_the_offline_attribute_is_refused_without_an_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let target = dir.path().join("n.md");
    fs::write(&target, b"x").expect("write");
    let status = std::process::Command::new("attrib")
        .arg("+O")
        .arg(&target)
        .status()
        .expect("attrib");
    assert!(status.success());
    let vault = Vault::open(dir.path()).expect("open");
    assert_eq!(vault.walk().expect("walk")[0].local, Some(false));
    assert!(matches!(
        vault.read(&path("n.md")),
        Err(VaultError::NotLocal { .. })
    ));
    assert_eq!(vault.byte_opens(), 0);
}
