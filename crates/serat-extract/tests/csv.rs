//! The supervisor and the real CSV worker together (task #292): the fixtures and the
//! hostile files through a confined child. FR-BIN-05, FR-BIN-06, FR-BIN-07,
//! NFR-REL-03, NFR-SEC-03.
#![cfg(target_os = "linux")]

mod support;

use std::sync::Arc;
use std::time::Instant;

use serat_core::{AssetExtractor, ExtractedBlock, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::{Limits, MAX_BLOCK_TEXT_BYTES};
use support::{Rig, Root, texts, worker_binary};

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-csv"),
            workers.join("serat-extract-csv"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

/// The blocks of an extraction that succeeded, and whether it was truncated.
fn extracted(name: &str, bytes: &[u8], limits: Limits) -> (Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write(name, bytes);
    match extractor(&rig, limits).extract(&path, hash) {
        ExtractionOutcome::Extracted {
            page_count,
            needs_ocr,
            truncated,
            blocks,
            ..
        } => {
            assert_eq!((page_count, needs_ocr), (None, false));
            (blocks.map(|b| b.expect("readable")).collect(), truncated)
        }
        other => panic!("not extracted: {other:?}"),
    }
}

fn read(name: &str, bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    extracted(name, bytes, Limits::default())
}

fn located(blocks: &[ExtractedBlock]) -> Vec<(&str, &str)> {
    blocks
        .iter()
        .map(|b| (b.locator.as_str(), b.text.as_str()))
        .collect()
}

#[test]
fn the_fixtures_are_extracted() {
    for (name, bytes, locator, text) in [
        (
            "comma.csv",
            &include_bytes!("../../serat-extract-worker/tests/fixtures/comma-quoted.csv")[..],
            "A1:C3",
            "item\tnote\tqty\napple\tred, crisp\t3\npear\ttwo lines \"quoted\"\t5",
        ),
        (
            "semicolon.csv",
            include_bytes!("../../serat-extract-worker/tests/fixtures/semicolon-bom.csv"),
            "A1:C3",
            "produk\tharga\tpajak\nkopi\t1,50\t0,30\nteh\t2,00\t0,40",
        ),
        (
            "tabs.tsv",
            include_bytes!("../../serat-extract-worker/tests/fixtures/tabs.tsv"),
            "A1:B3",
            "name\tcity\nAyu\tBandung\nBudi",
        ),
    ] {
        let (blocks, truncated) = read(name, bytes);
        assert_eq!(located(&blocks), [(locator, text)], "{name}");
        assert_eq!(blocks[0].kind, "table");
        assert!(!truncated);
    }
}

/// Git keeps the fixtures with LF, so CR LF is made here.
#[test]
fn cr_lf_reads_as_lf_does() {
    let lf = include_str!("../../serat-extract-worker/tests/fixtures/semicolon-bom.csv");
    let (blocks, _) = read("crlf.csv", lf.replace('\n', "\r\n").as_bytes());
    assert_eq!(blocks, read("lf.csv", lf.as_bytes()).0);
}

#[test]
fn fifty_records_make_a_block_and_empty_lines_are_not_records() {
    let file: String = (1..=120).map(|n| format!("r{n},x\n\n")).collect();
    let (blocks, _) = read("rows.csv", file.as_bytes());
    let locators: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    assert_eq!(locators, ["A1:B50", "A51:B100", "A101:B120"]);
    assert!(blocks[1].text.starts_with("r51\tx\n"));
}

#[test]
fn a_five_megabyte_quoted_cell_is_split_under_its_own_row() {
    let cell = "word ".repeat(1024 * 1024);
    let file = format!(
        "a,b\n1,\"{cell}\"\n2,{}\n3,z\n",
        "y".repeat(5 * 1024 * 1024)
    );
    assert!(file.len() > 10 * 1024 * 1024);
    let (blocks, truncated) = read("cell.csv", file.as_bytes());
    assert!(!truncated);
    assert!(blocks.iter().all(|b| b.text.len() <= MAX_BLOCK_TEXT_BYTES));
    let locators: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    assert_eq!(locators.first(), Some(&"A1:B1"));
    assert_eq!(locators.last(), Some(&"A4:B4"));
    let words: usize = blocks
        .iter()
        .filter(|b| b.locator == "A2:B2")
        .map(|b| b.text.matches("word").count())
        .sum();
    assert_eq!(words, 1024 * 1024);
}

#[test]
fn a_million_empty_rows_and_very_wide_ones_finish() {
    assert_eq!(read("lines.csv", &b"\n".repeat(1_000_000)).0, []);
    // Rows of nothing are counted and make no block.
    let empty = ",,\r\n".repeat(999_999);
    assert_eq!(read("commas.csv", empty.as_bytes()).0, []);
    let (blocks, truncated) = read("last.csv", format!("{empty}a,,\r\n").as_bytes());
    assert!(!truncated);
    assert_eq!(located(&blocks).len(), 1);
    assert_eq!(blocks[0].locator, "A999951:C1000000");

    // Cells cost JSON where they cost no text: no line may pass the supervisor's bound.
    let sparse = format!("{}x\n", ",".repeat(8000)).repeat(100);
    assert_eq!(read("sparse.csv", sparse.as_bytes()).0.len(), 50);
    let wide = format!("{}x\n", ",".repeat(200_000));
    assert!(!read("wide.csv", wide.as_bytes()).1);
    let quotes = format!("{}\n", "\"\"\"\",".repeat(30_000));
    assert!(!read("quotes.csv", quotes.as_bytes()).0.is_empty());
    let commas = vec![b','; 5 * 1024 * 1024];
    assert!(!read("one-line.csv", &commas).1);
}

#[test]
fn what_is_not_well_formed_is_read_or_said() {
    let (blocks, truncated) = read("open.csv", b"a,b\n1,\"never closed\n2,3\n");
    assert_eq!(located(&blocks), [("A1:B2", "a\tb\n1\tnever closed 2,3 ")]);
    assert!(!truncated);

    let (blocks, truncated) = read("latin1.csv", b"a,b\ncaf\xe9,\x00\x1b\n");
    assert_eq!(blocks[0].text, "a\tb\ncaf\u{fffd}\t  ");
    assert!(truncated);

    assert_eq!(read("empty.csv", b"").0, []);

    let rig = Rig::new();
    let (path, hash) = rig.write("wide.csv", b"\xff\xfea\x00,\x00b\x00");
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == "unsupported"),
        "{outcome:?}"
    );
}

/// A record is held whole, with some 8 bytes for each of its cells: one of very many
/// cells passes the memory cap, the worker aborts and that file is a cached `crashed`.
/// Small limits, for a small file.
#[test]
fn a_record_past_the_memory_cap_is_a_cached_crash() {
    let rig = Rig::new();
    let (path, hash) = rig.write("commas.csv", &vec![b','; 8 * 1024 * 1024]);
    let small = Limits {
        memory_bytes: 48 * 1024 * 1024,
        ..Limits::default()
    };
    let extractor = extractor(&rig, small);
    let outcome = extractor.extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == "crashed"),
        "{outcome:?}"
    );
    assert!(extractor.is_current("text/csv", hash));
}

#[test]
fn the_limits_on_blocks_and_text_truncate() {
    let file = "abcdefgh,ijklmnop\n".repeat(1000);
    let few = Limits {
        max_blocks: 3,
        ..Limits::default()
    };
    let (blocks, truncated) = extracted("blocks.csv", file.as_bytes(), few);
    assert_eq!((blocks.len(), truncated), (3, true));

    let little = Limits {
        max_text_bytes: 4000,
        ..Limits::default()
    };
    let (blocks, truncated) = extracted("text.csv", file.as_bytes(), little);
    assert!(truncated && blocks.iter().map(|b| b.text.len()).sum::<usize>() <= 4000);
}

/// NFR-PRF-09's input for this parser, below the queue: spawn to cache entry.
/// `cargo test --release -p serat-extract --test csv -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn ten_megabyte_extraction_time() {
    let file = "2026-01-02,a description of a purchase,42.50,paid\n".repeat(200_000);
    let mut cold: Vec<f64> = (0..20)
        .map(|_| {
            let rig = Rig::new();
            let (path, hash) = rig.write("big.csv", file.as_bytes());
            let extractor = extractor(&rig, Limits::default());
            let start = Instant::now();
            assert_eq!(texts(extractor.extract(&path, hash)).len(), 4000);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    cold.sort_by(f64::total_cmp);
    println!("10 MB: p50 {:.0} ms, p95 {:.0} ms", cold[10], cold[19]);
}
