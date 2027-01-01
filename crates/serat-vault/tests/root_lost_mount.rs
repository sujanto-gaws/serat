//! A real filesystem, taken off the vault's folder while the vault is open (task #399;
//! NFR-REL-01). The unmount is lazy, so the drive itself lives on: this shows where a
//! write by path goes, not what a pulled drive does to open files.
//!
//! Needs root and a mount namespace of its own:
//! `SERAT_ROOTLOST_MOUNT=1 unshare -m cargo test -p serat-vault --test root_lost_mount -- --ignored`
#![cfg(target_os = "linux")]
#![allow(clippy::disallowed_methods)] // Test code builds its own fixtures.

use serat_core::{FolderProblem, VaultError, VaultPath};
use serat_vault::{Expect, Vault};

/// Takes the drive off again if the test fails while it is on, so that the temporary
/// folder is not removed through it.
struct Mounted(String);

impl Drop for Mounted {
    fn drop(&mut self) {
        // Fails, harmlessly, when the test took the drive off itself.
        let _ = std::process::Command::new("umount")
            .args(["-q", "-l", &self.0])
            .status();
    }
}

#[test]
#[ignore = "needs root and `unshare -m`"]
fn nothing_is_written_into_the_mount_point_of_a_drive_that_went() {
    let run = |program: &str, args: &[&str]| {
        let status = std::process::Command::new(program)
            .args(args)
            .status()
            .expect(program);
        assert!(status.success(), "{program} {args:?}");
    };
    assert!(
        std::env::var_os("SERAT_ROOTLOST_MOUNT").is_some(),
        "run under `unshare -m` with SERAT_ROOTLOST_MOUNT=1"
    );

    let dir = tempfile::tempdir().expect("fixture");
    let root = dir.path().join("vault");
    std::fs::create_dir(&root).expect("mount point");
    let at = root.display().to_string();
    let image = dir.path().join("drive.img").display().to_string();
    run("truncate", &["-s", "32M", &image]);
    run("mkfs.ext4", &["-q", &image]);
    run("mount", &["-o", "loop", &image, &at]);
    let _mounted = Mounted(at.clone());
    std::fs::write(root.join("on-drive.md"), "on the drive\n").expect("fixture");
    let vault = Vault::open(&root).expect("open");
    let there = VaultPath::new("on-drive.md").expect("path");
    vault.read(&there).expect("read from the drive");
    run("umount", &["-l", &at]);
    for answer in [vault.read(&there).map(drop), vault.stat(&there).map(drop)] {
        assert!(
            matches!(
                answer,
                Err(VaultError::VaultFolder {
                    problem: FolderProblem::NotRecognised,
                    ..
                })
            ),
            "{answer:?}"
        );
    }
    let note = VaultPath::new("notes/a.md").expect("path");
    let answer = vault.write_atomic_if(&note, Expect::Absent, b"new\n");
    assert!(answer.is_err(), "{answer:?}");
    assert!(std::fs::read_dir(&root).expect("dir").next().is_none());
}
