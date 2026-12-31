//! A note the disk really refuses (#404; US-05, FR-VLT-01): listed by name through the
//! real walk and load, and read once the disk allows it, with its size and time unchanged.
//! Unix: a file without rights (nothing to test as root). Windows: a file another handle
//! holds without sharing.

#![allow(clippy::disallowed_methods)] // A test reads and writes its own fixtures.

use std::fs;
use std::path::Path;

use serat_core::{IndexWriter as _, NoteSource, UnreadReason};
use serat_index::external::{CatchUp, Reconciler};
use serat_index::{IndexHandle, Reader, rebuild};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// Holds `file` unreadable until dropped; `None` if this account reads it all the same.
#[cfg(unix)]
fn refuse(file: &Path) -> Option<Box<dyn std::any::Any>> {
    use std::os::unix::fs::PermissionsExt as _;

    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o600));
        }
    }
    fs::set_permissions(file, fs::Permissions::from_mode(0o000)).expect("chmod");
    let restore = Restore(file.to_owned());
    fs::read(file)
        .is_err()
        .then(|| Box::new(restore) as Box<dyn std::any::Any>)
}

#[cfg(windows)]
fn refuse(file: &Path) -> Option<Box<dyn std::any::Any>> {
    use std::os::windows::fs::OpenOptionsExt as _;

    Some(Box::new(
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(file)
            .expect("hold"),
    ))
}

fn unread(index: &Path) -> Vec<(String, UnreadReason)> {
    Reader::open(&serat_index::index_path(index))
        .expect("reader")
        .unread_notes_page(0, 500)
        .expect("page")
        .notes
        .into_iter()
        .map(|note| (note.path, note.reason))
        .collect()
}

#[test]
fn a_note_the_disk_refuses_is_listed_until_it_can_be_read() {
    let vault = tempfile::tempdir().expect("vault");
    let dir = tempfile::tempdir().expect("index");
    let file = vault.path().join("held.md");
    fs::write(&file, "# Held\n").expect("write");
    let Some(held) = refuse(&file) else {
        eprintln!("this account reads a file without rights; nothing to test");
        return;
    };
    let source = Vault::open(vault.path()).expect("open");
    rebuild(&source, &CommonMarkParser, vault.path(), dir.path()).expect("rebuild");
    assert_eq!(
        unread(dir.path()),
        [("held.md".to_owned(), UnreadReason::NotReadable)]
    );

    drop(held);
    let handle = IndexHandle::open(dir.path()).expect("index");
    let entries = source.entries().expect("walk");
    Reconciler::new(&handle)
        .catch_up(
            &source,
            &CommonMarkParser,
            &entries,
            CatchUp::PathsAndMtime,
            None,
        )
        .expect("catch-up");
    handle.writer().flush().expect("flush");
    assert_eq!(unread(dir.path()), []);
}
