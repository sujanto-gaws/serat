//! A real filesystem, taken off the vault's folder while the vault is open (task #399;
//! NFR-REL-01). The unmount is lazy, so the drive itself lives on: this shows where a
//! write by path goes, not what a pulled drive does to open files.
//!
//! Needs root and a mount namespace of its own:
//! `SERAT_ROOTLOST_MOUNT=1 unshare -m cargo test -p serat-vault --test root_lost_mount -- --ignored`
#![cfg(target_os = "linux")]
#![allow(clippy::disallowed_methods)] // Test code builds its own fixtures.

use serat_core::VaultPath;
use serat_vault::{Expect, Vault};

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
    let vault = Vault::open(&root).expect("open");
    run("umount", &["-l", &at]);
    let note = VaultPath::new("notes/a.md").expect("path");
    let answer = vault.write_atomic_if(&note, Expect::Absent, b"new\n");
    assert!(answer.is_err(), "{answer:?}");
    assert!(std::fs::read_dir(&root).expect("dir").next().is_none());
}
