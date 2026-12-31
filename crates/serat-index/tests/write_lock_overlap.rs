//! A batch must wait for a briefly held write lock, not fail (task #420; FR-VLT-04,
//! NFR-REL-01, FR-NAV-02; ADR-0002, ADR-0015, ADR-0019).

mod support;

use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serat_core::VaultPath;
use serat_index::external::Reconciler;
use serat_index::{IndexHandle, rebuild, schema};
use support::{DiskVault, LineParser};

/// How long the other connection keeps the write lock: far inside the 5 s busy timeout.
const HELD: Duration = Duration::from_millis(300);

/// The writer's transaction is deferred and `apply::remove` reads (`declared_name`)
/// before it writes. SQLite does not call the busy handler for a read transaction that
/// asks for the write lock, so the batch fails at once.
#[test]
fn a_deletion_batch_waits_for_a_briefly_held_write_lock() {
    let dir = tempfile::tempdir().expect("temp");
    let (root, index) = (dir.path().join("vault"), dir.path().join("index"));
    fs::create_dir_all(&root).expect("mkdir");
    fs::write(root.join("a.md"), "# A\n").expect("write");
    let parser = LineParser::default();
    let vault = DiskVault::new(&root);
    rebuild(&vault, &parser, &root, &index).expect("rebuild");
    let handle = IndexHandle::open(&index).expect("open");
    let reconciler = Reconciler::new(&handle);
    fs::remove_file(root.join("a.md")).expect("remove");

    let other = schema::open(&serat_index::index_path(&index)).expect("second connection");
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        locked_tx.send(()).expect("send");
        std::thread::sleep(HELD);
        other.execute_batch("ROLLBACK").expect("unlock");
    });
    locked_rx.recv().expect("locked");

    let started = Instant::now();
    let path = VaultPath::new("a.md").expect("path");
    let result = reconciler.index_paths(&vault, &parser, &|_, _| false, &[path]);
    let took = started.elapsed();
    holder.join().expect("holder");
    let outcome = result.unwrap_or_else(|e| {
        panic!("failed after {took:?} with the lock held {HELD:?} and a 5 s busy timeout: {e}")
    });
    assert_eq!(outcome.removed, 1);
}
