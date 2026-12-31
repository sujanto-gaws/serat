//! A file another process holds a lease on is read once the lease is given up (task
//! #388; NFR-REL-01). Samba takes such leases for its kernel oplocks, and an open with
//! `O_NONBLOCK` is refused at once while one stands.
//!
//! The holder is a child process: `fcntl(F_SETLEASE)` needs `unsafe`, which this
//! workspace forbids. **These tests need `python3` on the path.**
#![cfg(target_os = "linux")]

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serat_core::{NoteSource as _, VaultPath};
use serat_vault::{Expect, Vault, hash_bytes};

/// Holds a write lease on the file for the given seconds, ignoring the signal that
/// asks for it back.
const HOLD: &str = "
import fcntl, os, signal, sys, time
signal.signal(signal.SIGIO, signal.SIG_IGN)
fd = os.open(sys.argv[1], os.O_RDWR)
fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_WRLCK)
print('held', flush=True)
time.sleep(float(sys.argv[2]))
fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_UNLCK)
time.sleep(60)
";

struct Holder(Child);

impl Holder {
    fn of(file: &Path, seconds: f32) -> Self {
        let mut child = Command::new("python3")
            .args(["-I", "-c", HOLD])
            .arg(file)
            .arg(seconds.to_string())
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("read");
        let holder = Self(child);
        assert_eq!(line, "held\n", "no lease was taken");
        holder
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn vault() -> (tempfile::TempDir, Vault, VaultPath) {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.md"), "a\n").expect("write");
    let vault = Vault::open(dir.path()).expect("open");
    (dir, vault, VaultPath::new("a.md").expect("path"))
}

#[test]
fn a_read_and_a_save_wait_for_a_lease_to_be_given_up() {
    let (dir, vault, path) = vault();
    let holder = Holder::of(&dir.path().join("a.md"), 1.0);
    let asked = Instant::now();
    assert_eq!(vault.read(&path).expect("read").bytes, b"a\n");
    assert!(
        asked.elapsed() >= Duration::from_millis(500),
        "never held up"
    );
    drop(holder);

    let _holder = Holder::of(&dir.path().join("a.md"), 1.0);
    vault
        .write_atomic_if(&path, Expect::Hash(hash_bytes(b"a\n")), b"b\n")
        .expect("save");
    assert_eq!(vault.read(&path).expect("read").bytes, b"b\n");
}

#[test]
fn a_lease_that_is_kept_fails_the_read_in_bounded_time() {
    let (dir, vault, path) = vault();
    let _holder = Holder::of(&dir.path().join("a.md"), 60.0);
    let asked = Instant::now();
    let error = vault.read(&path).expect_err("leased");
    let waited = asked.elapsed();
    assert!(
        waited >= Duration::from_secs(5) && waited < Duration::from_secs(30),
        "{waited:?}: {error}"
    );
}

/// One rebuild or catch-up waits ten seconds in all, however many files are leased,
/// and what it gave up on is handed out to be read again. This takes those 10 s.
#[test]
fn the_reads_of_one_bulk_source_share_an_allowance_and_note_what_they_gave_up_on() {
    let (dir, vault, _) = vault();
    let names = ["b.md", "c.md", "d.md"];
    let holders: Vec<Holder> = names
        .iter()
        .map(|name| {
            std::fs::write(dir.path().join(name), "x\n").expect("write");
            Holder::of(&dir.path().join(name), 60.0)
        })
        .collect();
    let paths = names.map(|name| VaultPath::new(name).expect("path"));

    let bulk = vault.bulk();
    let asked = Instant::now();
    for path in &paths {
        bulk.load(path).expect_err("leased");
    }
    let waited = asked.elapsed();
    // Three waits of their own would be 15 s.
    assert!(
        waited >= Duration::from_secs(10) && waited < Duration::from_secs(14),
        "{waited:?}"
    );

    assert!(vault.leased_since(Duration::from_secs(60)).is_empty());
    drop(holders);
    // Another `Vault` over the same root is told too.
    let other = Vault::open(dir.path()).expect("open");
    assert_eq!(other.leased_since(Duration::ZERO), paths);
    assert!(vault.leased_since(Duration::ZERO).is_empty());
    for path in &paths {
        assert_eq!(vault.read(path).expect("read").bytes, b"x\n");
    }
}
