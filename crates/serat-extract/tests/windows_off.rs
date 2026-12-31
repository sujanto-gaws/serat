//! Windows as it ships (#258; ADR-0024 Amendment 9, FR-BIN-05, NFR-SEC-03): without
//! the feature `windows-workers` no worker is started and nothing is made.
#![cfg(all(windows, not(feature = "windows-workers")))]

mod support;

use std::path::PathBuf;

use serat_core::{AssetExtractor, ExtractionOutcome};
use support::Rig;

/// The folder Windows makes with the container's profile.
fn profile_folder() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA");
    PathBuf::from(local)
        .join("Packages")
        .join("serat.extraction")
}

#[test]
fn nothing_is_started_or_created() {
    let folder = profile_folder();
    let before = folder.exists();
    // A hosted runner has had no Serat before this.
    if std::env::var_os("SERAT_WINDOWS_STRICT").is_some() {
        assert!(!before, "{}", folder.display());
    }
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\n");
    // A worker that would answer, were it started.
    let outcome = rig.extractor("ok").extract(&path, hash);
    match outcome {
        ExtractionOutcome::Off { detail } => assert_eq!(
            detail,
            "this version of Serat does not read documents on Windows yet"
        ),
        other => panic!("not off: {other:?}"),
    }
    assert_eq!(folder.exists(), before);
}
