//! A named pipe in the vault blocks no read (task #388; FR-VLT-01, NFR-REL-01).
//! Opening one for reading waits for a writer, for ever if none comes.
//!
//! The operations run in a child process with a time limit, so that a regression fails
//! the test instead of hanging it. This file holds no index writer, so the `mkfifo`
//! it spawns inherits no `flock` (task #189).
#![cfg(unix)]

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serat_core::{VaultError, VaultPath};
use serat_vault::{Expect, IGNORE_FILE, Vault, hash_bytes, patch::Edit};

const CHILD: &str = "SERAT_NAMED_PIPE_VAULT";
const PIPES: [&str; 2] = ["x.md", "x.pdf"];

fn refused<T>(what: &str, result: Result<T, VaultError>) {
    assert!(result.is_err(), "{what} read a named pipe");
}

/// The child's half. Prints each step first, so that the parent can name the one that
/// blocked.
#[test]
fn child_reads_the_pipes() {
    let Some(root) = std::env::var_os(CHILD) else {
        return;
    };
    let step = |name: &str| eprintln!("step: {name}");
    step("open the vault, with a pipe as its ignore file");
    let vault = Vault::open(root).expect("open");

    step("walk");
    let listed: Vec<String> = vault
        .walk()
        .expect("walk")
        .iter()
        .map(|entry| entry.path.as_str().to_owned())
        .collect();
    assert_eq!(listed, ["real.md"]);
    step("walk_dir");
    assert_eq!(
        vault
            .walk_dir(&VaultPath::new("sub").expect("path"))
            .expect("walk_dir"),
        []
    );
    step("walk_tree");
    let mut names = Vec::new();
    vault
        .walk_tree("", |_, entries| {
            names.extend(entries.iter().map(|entry| entry.name.to_string()));
        })
        .expect("walk_tree");
    assert!(names.iter().any(|name| name == "real.md"), "{names:?}");
    assert!(!names.iter().any(|name| name.starts_with('x')), "{names:?}");

    step("append_gitignore_entry, with a pipe as .gitignore");
    assert!(vault.append_gitignore_entry().is_err(), "read a named pipe");

    for name in PIPES {
        let path = VaultPath::new(name).expect("path");
        step("read");
        refused("read", vault.read(&path));
        step("read_hydrating");
        refused("read_hydrating", vault.read_hydrating(&path));
        step("read_if_changed");
        refused("read_if_changed", vault.read_if_changed(&path, None));
        step("open_cold");
        let absolute = vault.resolve(&path).expect("resolve");
        refused("open_cold", vault.open_cold(&absolute, name, 0));
        step("hydrate_with");
        refused(
            "hydrate_with",
            vault.hydrate_with(&path, |_| std::ops::ControlFlow::Continue(())),
        );
        step("write_atomic_if");
        refused(
            "write_atomic_if",
            vault.write_atomic_if(&path, Expect::Hash(hash_bytes(b"")), b"new"),
        );
        step("write_atomic_if, create");
        refused(
            "create over",
            vault.write_atomic_if(&path, Expect::Absent, b"new"),
        );
    }
    let note = VaultPath::new("x.md").expect("path");
    step("write_patch");
    let edits: [Edit; 0] = [];
    refused(
        "write_patch",
        vault.write_patch(&note, hash_bytes(b""), &edits),
    );
    step("diff_against_disk");
    refused(
        "diff",
        vault.diff_against_disk(&note, hash_bytes(b""), "a\n"),
    );
    step("done");
}

#[test]
fn a_named_pipe_blocks_no_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("real.md"), "a\n").expect("write");
    std::fs::create_dir(dir.path().join("sub")).expect("dir");
    let pipes = PIPES
        .iter()
        .map(|name| dir.path().join(name))
        .chain([IGNORE_FILE, ".gitignore", "sub/x.md"].map(|name| dir.path().join(name)));
    let made = Command::new("mkfifo").args(pipes).status().expect("mkfifo");
    assert!(made.success());

    let mut child = Command::new(std::env::current_exe().expect("exe"))
        .args(["--exact", "child_reads_the_pipes", "--nocapture"])
        .env(CHILD, dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break Some(status);
        }
        if started.elapsed() > Duration::from_secs(30) {
            child.kill().expect("kill");
            child.wait().expect("reap");
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut log = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut log)
        .expect("log");
    let status = status.unwrap_or_else(|| panic!("blocked:\n{log}"));
    assert!(status.success() && log.contains("step: done"), "{log}");
}
