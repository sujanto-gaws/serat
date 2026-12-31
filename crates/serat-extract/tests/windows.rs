//! The supervisor on Windows (task #258): the failure kinds the contract names for a
//! worker the confinement stops, the real PDF worker under it, and that worker's
//! refusal to run without it. The probes of what the confinement denies are
//! `src/windows_tests.rs`. FR-BIN-07, NFR-REL-03, NFR-SEC-03.
#![cfg(windows)]

mod support;

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;

use serat_core::{AssetExtractor, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use support::{Rig, Root, install, texts, worker_binary};

const FIXTURE: &[u8] = include_bytes!("../../serat-extract-worker/tests/fixtures/three-pages.pdf");

fn failed(outcome: &ExtractionOutcome) -> &str {
    match outcome {
        ExtractionOutcome::Failed { error, .. } => error,
        other => panic!("not a cached failure: {other:?}"),
    }
}

#[test]
fn a_confined_worker_keeps_the_contract() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\ntwo\n");
    let outcome = rig.extractor("ok").extract(&path, hash);
    assert_eq!(texts(outcome), ["one", "two"]);
}

#[test]
fn allocating_past_the_cap_is_a_crash() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\n");
    let limits = Limits {
        memory_bytes: 128 * 1024 * 1024,
        ..Limits::default()
    };
    let outcome = rig.with_limits("allocate", limits).extract(&path, hash);
    assert_eq!(failed(&outcome), "crashed", "{outcome:?}");
}

#[test]
fn looping_past_the_clock_is_timed_out() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\n");
    let limits = Limits {
        wall_clock_ms: 5_000,
        ..Limits::default()
    };
    let outcome = rig.with_limits("hang", limits).extract(&path, hash);
    assert_eq!(failed(&outcome), "timed_out", "{outcome:?}");
}

/// The gate's clause 3, below the index: a phrase inside a PDF, from a worker installed
/// in a folder with spaces and non-ASCII letters that no container could read before.
#[test]
fn the_pdf_worker_extracts_a_phrase_under_confinement() {
    let rig = Rig::new();
    let (path, hash) = rig.write("three.pdf", FIXTURE);
    let workers = rig.dir.path().join("Program Files ünï 中");
    std::fs::create_dir(&workers).expect("workers");
    install(
        &worker_binary("serat-extract-pdf"),
        &workers,
        "serat-extract-pdf",
    );
    let extractor = Extractor::new(
        workers,
        rig.serat(),
        Arc::new(Root(rig.vault())),
        Limits::default(),
    )
    .expect("extractor");
    let text = texts(extractor.extract(&path, hash)).join("\n");
    assert!(text.contains("The quick brown fox"), "{text:?}");
}

/// The control arm of the worker's own check: started as any process is, it says it
/// cannot be confined and reads nothing of the file.
#[test]
fn a_worker_started_unconfined_refuses() {
    let mut child = Command::new(worker_binary("serat-extract-pdf"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn");
    let request = serde_json::json!({
        "protocol": serat_extract::contract::PROTOCOL_VERSION,
        "input_bytes": 0,
        "hash": "",
        "limits": Limits::default(),
    });
    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{request}").expect("request");
    drop(stdin);
    let out = child.wait_with_output().expect("wait");
    let said = String::from_utf8_lossy(&out.stdout);
    println!("{said}");
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("confinement_unavailable"), "{said}");
    assert!(!said.contains("hello"), "{said}");
}
