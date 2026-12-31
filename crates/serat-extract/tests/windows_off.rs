//! Windows as it ships (#258; ADR-0024 Amendment 9, FR-BIN-05, NFR-SEC-03): without
//! the feature `windows-workers` no worker is started and nothing is made.
#![cfg(all(windows, not(feature = "windows-workers")))]

mod support;

use std::path::PathBuf;

use serat_core::{AssetExtractor, ExtractionOutcome};
use serat_extract::contract::{
    Block, BlockKind, CACHE_RECORD_VERSION, CacheHeader, Done, Format, Limits, Locator, Message,
    cache_entry_path,
};
use serat_extract::extractor_id;
use support::{Rig, texts};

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
    // Text cached before, by a version that could read: written by hand, since no
    // worker runs here.
    let (cached, cached_hash) = rig.write("kept.pdf", b"kept\n");
    let id = extractor_id(Format::Pdf);
    let header = CacheHeader {
        record: CACHE_RECORD_VERSION,
        extractor: id,
        hash: cached_hash.to_hex(),
        extracted_at: 0,
        limits: Limits::default(),
        attempts: 1,
    };
    let block = Message::Block(Block {
        kind: BlockKind::Para,
        text: "read before".to_owned(),
        locator: Locator::Page { page: 1 },
        heading_path: Vec::new(),
        rows: Vec::new(),
    });
    let done = Message::Done(Done {
        blocks: 1,
        page_count: Some(1),
        needs_ocr: false,
        truncated: false,
        meta: None,
    });
    let entry = rig
        .serat()
        .join("extract")
        .join(cache_entry_path(id, &cached_hash.to_hex()).expect("a hash"));
    std::fs::create_dir_all(entry.parent().expect("parent")).expect("mkdir");
    let lines = [
        serde_json::to_string(&header),
        serde_json::to_string(&block),
        serde_json::to_string(&done),
    ]
    .map(|line| line.expect("json") + "\n");
    std::fs::write(&entry, lines.concat()).expect("entry");

    let (path, hash) = rig.write("a.pdf", b"one\n");
    // A worker that would answer, were it started.
    let outcome = rig.extractor("ok").extract(&path, hash);
    match outcome {
        ExtractionOutcome::Off { detail } => assert_eq!(
            detail,
            "This version of Serat does not read documents on Windows yet."
        ),
        other => panic!("not off: {other:?}"),
    }
    // Served with extraction off, and the file that was turned down left nothing.
    let served = rig.extractor("ok").extract(&cached, cached_hash);
    assert_eq!(texts(served), ["read before"]);
    assert_eq!(rig.cache_files(), [entry]);
    assert_eq!(folder.exists(), before);
}
