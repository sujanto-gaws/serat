//! The supervisor on Windows (task #258): the failure kinds the contract names for a
//! worker the confinement stops, the real PDF worker under it, and that worker's
//! refusal to run without it. The probes of what the confinement denies are
//! `src/windows_tests.rs`. FR-BIN-07, NFR-REL-03, NFR-SEC-03.
// Without the feature nothing is started: `windows_off.rs`.
#![cfg(all(windows, feature = "windows-workers"))]

mod support;

use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use serat_core::{AssetExtractor, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::{Format, Limits};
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
/// cannot be confined and sends no `Hello`, after which no supervisor sends the file.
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

/// Why extraction went off.
fn off(outcome: ExtractionOutcome) -> String {
    match outcome {
        // Bounded, and no path of this machine (ADR-0024 Amendment 9 §6).
        ExtractionOutcome::Off { detail } => {
            assert!(detail.len() <= 512 && !detail.contains(":\\"), "{detail}");
            detail
        }
        other => panic!("not off: {other:?}"),
    }
}

/// A step of the confinement that fails refuses the worker: here the job, which takes no
/// limit of zero.
#[test]
fn a_failed_step_turns_extraction_off() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\n");
    let limits = Limits {
        memory_bytes: 0,
        ..Limits::default()
    };
    let detail = off(rig.with_limits("ok", limits).extract(&path, hash));
    assert!(detail.starts_with("job: "), "{detail}");
}

/// A worker Windows will not run at all (error 193) is off with the reason, and not a
/// file put off for later.
#[test]
fn a_worker_windows_will_not_run_turns_extraction_off() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"one\n");
    let workers = rig.dir.path().join("broken");
    std::fs::create_dir(&workers).expect("workers");
    std::fs::write(workers.join("serat-extract-pdf.exe"), "not a program").expect("file");
    let extractor = Extractor::new(
        workers,
        rig.serat(),
        Arc::new(Root(rig.vault())),
        Limits::default(),
    )
    .expect("extractor");
    let detail = off(extractor.extract(&path, hash));
    assert!(detail.starts_with("create: "), "{detail}");
}

/// A zip of these parts, which is what DOCX, XLSX, PPTX and EPUB are.
fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in parts {
        zip.start_file(*name, options).expect("entry");
        zip.write_all(data.as_bytes()).expect("data");
    }
    zip.finish().expect("zip").into_inner()
}

/// Every format's worker, a document of it made here, and a phrase that is in it.
fn sample(format: Format) -> (&'static str, Vec<u8>, &'static str) {
    match format {
        Format::Pdf => ("three.pdf", FIXTURE.to_vec(), "The quick brown fox"),
        Format::Csv => ("b.csv", b"name,note\nmarble,quarry\n".to_vec(), "marble"),
        Format::Eml => {
            let mail = b"From: a@example.com\r\nSubject: hello\r\n\r\nviolet tariff\r\n";
            ("h.eml", mail.to_vec(), "violet tariff")
        }
        Format::Docx => {
            let docx = package(&[(
                "word/document.xml",
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>walnut ledger</w:t></w:r></w:p></w:body></w:document>"#,
            )]);
            ("d.docx", docx, "walnut ledger")
        }
        Format::Xlsx => {
            let xlsx = package(&[
                (
                    "xl/workbook.xml",
                    r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="r1"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c t="inlineStr"><is><t>copper invoice</t></is></c></row></sheetData></worksheet>"#,
                ),
            ]);
            ("e.xlsx", xlsx, "copper invoice")
        }
        Format::Pptx => {
            let pptx = package(&[
                (
                    "ppt/presentation.xml",
                    r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
                ),
                (
                    "ppt/slides/slide1.xml",
                    r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr/></p:nvSpPr><p:txBody><a:p><a:r><a:t>granite roadmap</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
                ),
            ]);
            ("f.pptx", pptx, "granite roadmap")
        }
        Format::Epub => {
            let epub = package(&[
                ("mimetype", "application/epub+zip"),
                (
                    "META-INF/container.xml",
                    r#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
                ),
                (
                    "book.opf",
                    r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#,
                ),
                (
                    "c1.xhtml",
                    r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>saffron harbour</p></body></html>"#,
                ),
            ]);
            ("g.epub", epub, "saffron harbour")
        }
    }
}

/// The real worker of `format`, installed in `workers` and confined, finds the phrase of
/// its sample.
fn extracts_from(workers: PathBuf, format: Format) {
    let (name, bytes, phrase) = sample(format);
    let rig = Rig::new();
    let (path, hash) = rig.write(name, &bytes);
    let extractor = Extractor::new(
        workers,
        rig.serat(),
        Arc::new(Root(rig.vault())),
        Limits::default(),
    )
    .expect("extractor");
    let text = texts(extractor.extract(&path, hash)).join("\n");
    assert!(text.contains(phrase), "{name}: {text:?}");
}

/// [`extracts_from`] a folder of its own.
fn extracts(format: Format) {
    let dir = tempfile::tempdir().expect("temp dir");
    let worker = format.worker_name();
    install(&worker_binary(&worker), dir.path(), &worker);
    extracts_from(dir.path().to_owned(), format);
}

/// Task #375: the workers where `tests/desktop-check.ps1` put them (`SERAT_WORKER_DIR`),
/// under Program Files and in a folder of the user's.
#[test]
#[ignore = "run by tests/desktop-check.ps1"]
fn every_format_extracts_from_the_installed_folder() {
    let workers = std::env::var_os("SERAT_WORKER_DIR").expect("SERAT_WORKER_DIR");
    for format in Format::ALL {
        println!("{}", format.worker_name());
        extracts_from(PathBuf::from(&workers), format);
    }
}

#[test]
fn the_csv_worker_runs_confined() {
    extracts(Format::Csv);
}

#[test]
fn the_eml_worker_runs_confined() {
    extracts(Format::Eml);
}

#[test]
fn the_docx_worker_runs_confined() {
    extracts(Format::Docx);
}

#[test]
fn the_xlsx_worker_runs_confined() {
    extracts(Format::Xlsx);
}

#[test]
fn the_pptx_worker_runs_confined() {
    extracts(Format::Pptx);
}

#[test]
fn the_epub_worker_runs_confined() {
    extracts(Format::Epub);
}
