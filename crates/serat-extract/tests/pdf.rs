//! The supervisor and the real PDF worker together (task #257): the fixture through a
//! confined child, then from the cache. FR-BIN-05, FR-BIN-06, FR-BIN-08, NFR-PRF-09.
#![cfg(target_os = "linux")]

mod support;

use std::sync::Arc;
use std::time::Instant;

use serat_core::{AssetExtractor, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use support::{Rig, Root, texts, worker_binary};

const FIXTURE: &[u8] = include_bytes!("../../serat-extract-worker/tests/fixtures/three-pages.pdf");

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-pdf"),
            workers.join("serat-extract-pdf"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

#[test]
fn a_pdf_is_extracted_under_confinement_and_then_from_the_cache() {
    let rig = Rig::new();
    let (path, hash) = rig.write("three.pdf", FIXTURE);
    let extractor = extractor(&rig, Limits::default());
    assert!(!extractor.is_current("application/pdf", hash));
    let ExtractionOutcome::Extracted {
        page_count,
        needs_ocr,
        truncated,
        extracted_at,
        blocks,
        ..
    } = extractor.extract(&path, hash)
    else {
        panic!("not extracted");
    };
    assert_eq!((page_count, needs_ocr, truncated), (Some(3), false, false));
    let blocks: Vec<_> = blocks.map(|b| b.expect("readable")).collect();
    let locators: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    assert_eq!(locators, ["p:1", "p:2", "p:3"]);
    assert_eq!(
        blocks[0].text,
        "Serat fixture, page one\nThe quick brown fox"
    );
    assert!(extractor.is_current("application/pdf", hash));

    // With the worker gone, only the cache can answer.
    std::fs::remove_file(rig.dir.path().join("installed/serat-extract-pdf")).expect("uninstall");
    let again = extractor.extract(&path, hash);
    assert!(
        matches!(again, ExtractionOutcome::Extracted { extracted_at: then, .. } if then == extracted_at)
    );
    assert_eq!(
        texts(again),
        blocks.iter().map(|b| b.text.clone()).collect::<Vec<_>>()
    );
}

/// The worker past `RLIMIT_AS` aborts: a cached `crashed`, tried again when the limits
/// change.
#[test]
fn a_worker_out_of_memory_is_a_cached_failure() {
    let rig = Rig::new();
    let mut big = FIXTURE.to_vec();
    big.resize(64 * 1024 * 1024, b' ');
    let (path, hash) = rig.write("big.pdf", &big);
    let small = Limits {
        memory_bytes: 48 * 1024 * 1024,
        ..Limits::default()
    };
    let outcome = extractor(&rig, small).extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == "crashed"),
        "{outcome:?}"
    );
    assert_eq!(rig.cache_files().len(), 1);
    assert_eq!(
        texts(extractor(&rig, Limits::default()).extract(&path, hash)).len(),
        3
    );
}

/// NFR-PRF-09's input for a real parser, below the queue: spawn to cache entry.
/// `cargo test --release -p serat-extract --test pdf -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn fixture_extraction_time() {
    let mut cold: Vec<f64> = (0..100)
        .map(|_| {
            let rig = Rig::new();
            let (path, hash) = rig.write("three.pdf", FIXTURE);
            let extractor = extractor(&rig, Limits::default());
            let start = Instant::now();
            assert_eq!(texts(extractor.extract(&path, hash)).len(), 3);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    cold.sort_by(f64::total_cmp);
    println!("cold p50 {:.2} ms, p95 {:.2} ms", cold[50], cold[95]);
}
