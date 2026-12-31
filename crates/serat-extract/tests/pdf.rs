//! The supervisor and the real PDF worker together (task #257): the fixture through a
//! confined child, then from the cache. FR-BIN-05, FR-BIN-06, FR-BIN-08, NFR-PRF-09.
#![cfg(any(target_os = "linux", all(windows, feature = "windows-workers")))]

mod support;

use std::sync::Arc;
use std::time::Instant;

use serat_core::{AssetExtractor, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use support::{Rig, Root, install, texts, worker_binary};

const FIXTURE: &[u8] = include_bytes!("../../serat-extract-worker/tests/fixtures/three-pages.pdf");

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        install(
            &worker_binary("serat-extract-pdf"),
            &workers,
            "serat-extract-pdf",
        );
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
    uninstall(&rig);
    let again = extractor.extract(&path, hash);
    assert!(
        matches!(again, ExtractionOutcome::Extracted { extracted_at: then, .. } if then == extracted_at)
    );
    assert_eq!(
        texts(again),
        blocks.iter().map(|b| b.text.clone()).collect::<Vec<_>>()
    );
}

fn uninstall(rig: &Rig) {
    let name = format!("serat-extract-pdf{}", std::env::consts::EXE_SUFFIX);
    std::fs::remove_file(rig.dir.path().join("installed").join(name)).expect("uninstall");
}

/// The worker past its memory limit aborts: a cached `crashed`, tried again when the limits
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

/// `lopdf` follows a chain of stream lengths, each in the next object, by recursion
/// with no bound: the worker's stack overflows and it aborts. The process boundary
/// makes that one file's cached `crashed`.
#[test]
fn a_parser_that_overflows_its_stack_is_a_cached_crash() {
    const LINKS: usize = 100_000;
    let mut file = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |file: &mut Vec<u8>, body: String| {
        offsets.push(file.len());
        file.extend(format!("{} 0 obj\n{body}\nendobj\n", offsets.len()).bytes());
    };
    object(&mut file, "<< /Type /Catalog /Pages 2 0 R >>".to_owned());
    object(&mut file, "<< /Type /Pages /Kids [] /Count 0 >>".to_owned());
    for number in 3..3 + LINKS {
        let next = number + 1;
        object(
            &mut file,
            format!("<< /Length {next} 0 R >>\nstream\nx\nendstream"),
        );
    }
    object(&mut file, "1".to_owned());
    let xref = file.len();
    let size = offsets.len() + 1;
    file.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
    for offset in offsets {
        file.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    file.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes(),
    );

    let rig = Rig::new();
    let (path, hash) = rig.write("chain.pdf", &file);
    let crashed = |outcome: ExtractionOutcome| {
        assert!(
            matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == "crashed"),
            "{outcome:?}"
        );
    };
    let extractor = extractor(&rig, Limits::default());
    crashed(extractor.extract(&path, hash));
    assert!(extractor.is_current("application/pdf", hash));
    // From the cache: there is no worker left to crash.
    uninstall(&rig);
    crashed(extractor.extract(&path, hash));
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
