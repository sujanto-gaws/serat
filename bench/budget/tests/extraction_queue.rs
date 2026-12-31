//! The extraction queue end to end (task #260): a real vault, the real supervisor and
//! cache, and the confined test child, which parses nothing. It lives here because a
//! product crate may not link both serat-index and serat-extract (architecture §2.1).
//! FR-BIN-07, FR-BIN-08, FR-BIN-09, NFR-REL-03, NFR-SEC-03, C-02.
#![cfg(target_os = "linux")]

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serat_extract::Extractor;
use serat_extract::contract::{Format, Limits, Locator};
use serat_index::{
    ExtractionQueue, HitLocation, IndexHandle, OffReason, QueueOptions, Reader, SearchOutcome,
};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// Build one binary of `serat-extract-worker` and say where it is.
fn worker_binary(name: &str) -> PathBuf {
    let out = Command::new(env!("CARGO"))
        .args(["build", "-p", "serat-extract-worker", "--bin", name])
        .arg("--message-format=json")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let wanted = format!("\"name\":\"{name}\"");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.contains(&wanted))
        .find_map(|line| {
            let (_, after) = line.split_once("\"executable\":\"")?;
            Some(PathBuf::from(after.split('"').next()?))
        })
        .expect("the binary's path")
}

fn test_child() -> &'static Path {
    static CHILD: OnceLock<PathBuf> = OnceLock::new();
    CHILD.get_or_init(|| worker_binary("serat-extract-spike"))
}

/// On tmpfs where there is one, as serat-app's `test_temp_dir` has it
/// (`docs/05-testing/sigbus-105.md`). Exclusive locking is no alternative, because the
/// queue reads over connections of its own.
fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .expect("temp")
}

struct Rig {
    dir: tempfile::TempDir,
    vault: Arc<Vault>,
}

impl Rig {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = temp_dir();
        let root = dir.path().join("vault");
        std::fs::create_dir(&root).expect("vault");
        for (name, text) in files {
            std::fs::write(root.join(name), text).expect("asset");
        }
        let vault = Arc::new(Vault::open(&root).expect("open"));
        Self { dir, vault }
    }

    fn serat(&self) -> PathBuf {
        self.vault.root().join(".serat")
    }

    /// Open the index, rebuilding it if it is not there.
    fn index(&self) -> IndexHandle {
        serat_index::open_or_rebuild(
            self.vault.root(),
            &self.serat(),
            &*self.vault,
            &CommonMarkParser,
            &|_| {},
        )
        .expect("index")
        .0
    }

    /// A queue over workers that all behave as `mode`.
    fn queue(&self, handle: &IndexHandle, mode: &str) -> ExtractionQueue {
        let workers = self.dir.path().join("workers").join(mode);
        if !workers.exists() {
            std::fs::create_dir_all(&workers).expect("workers");
            for format in Format::ALL {
                std::os::unix::fs::symlink(test_child(), workers.join(format.worker_name()))
                    .expect("link");
            }
        }
        Self::queue_over(self, handle, workers)
    }

    fn queue_over(&self, handle: &IndexHandle, workers: PathBuf) -> ExtractionQueue {
        let extractor = Extractor::new(
            workers,
            self.serat(),
            Arc::clone(&self.vault) as _,
            Limits::default(),
        )
        .expect("extractor");
        ExtractionQueue::start(
            handle.index_dir(),
            handle.writer(),
            Arc::new(extractor),
            QueueOptions {
                retry_after: Duration::from_millis(5),
                ..QueueOptions::default()
            },
        )
        .expect("queue")
    }

    fn states(&self) -> Vec<(String, String, Option<String>)> {
        let conn = Connection::open(serat_index::index_path(&self.serat())).expect("open");
        let mut statement = conn
            .prepare(
                "SELECT n.path, a.extract_state, a.extract_error
                   FROM assets a JOIN notes n ON n.id = a.note_id ORDER BY n.path",
            )
            .expect("prepare");
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query")
            .map(|row| row.expect("row"))
            .collect()
    }

    fn texts(&self) -> Vec<String> {
        let conn = Connection::open(serat_index::index_path(&self.serat())).expect("open");
        let mut statement = conn
            .prepare(
                "SELECT n.path || ' ' || b.locator || ' ' || b.text
                   FROM blocks b JOIN notes n ON n.id = b.note_id ORDER BY n.path, b.ord",
            )
            .expect("prepare");
        statement
            .query_map([], |row| row.get(0))
            .expect("query")
            .map(|row| row.expect("row"))
            .collect()
    }
}

fn idle(queue: &ExtractionQueue) {
    let started = Instant::now();
    while !queue.is_idle() {
        assert!(started.elapsed() < Duration::from_secs(60), "not idle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn all(rig: &Rig, state: &str) -> bool {
    rig.states().iter().all(|(_, s, _)| s == state)
}

const FILES: &[(&str, &str)] = &[("a.pdf", "Title\nfirst line\n"), ("b.csv", "one\ntwo\n")];

#[test]
fn a_rebuild_takes_its_text_from_the_cache() {
    let rig = Rig::new(FILES);
    let handle = rig.index();
    let queue = rig.queue(&handle, "ok");
    idle(&queue);
    queue.shutdown();
    assert!(all(&rig, "extracted"), "{:?}", rig.states());
    let first = rig.texts();
    assert_eq!(first.len(), 4);
    handle.close().expect("close");

    std::fs::remove_file(serat_index::index_path(&rig.serat())).expect("delete the index");
    let handle = rig.index();
    assert!(all(&rig, "pending"));
    // A worker that would crash is never run.
    let queue = rig.queue(&handle, "crash");
    idle(&queue);
    assert!(all(&rig, "extracted"), "{:?}", rig.states());
    assert_eq!(rig.texts(), first);
}

#[test]
fn a_child_that_dies_or_is_killed_leaves_what_the_contract_says() {
    let rig = Rig::new(FILES);
    let handle = rig.index();

    // Dead before it saw the file: the installation's fault, so the rows wait.
    let queue = rig.queue(&handle, "crash-early");
    idle(&queue);
    queue.shutdown();
    assert!(all(&rig, "pending"), "{:?}", rig.states());

    // Killed by the queue's shutdown while the worker hangs mid-answer: nothing is
    // kept.
    let queue = rig.queue(&handle, "half");
    let started = Instant::now();
    while queue.in_flight() != 2 {
        assert!(started.elapsed() < Duration::from_secs(60), "not claimed");
        std::thread::sleep(Duration::from_millis(5));
    }
    queue.shutdown();
    assert!(all(&rig, "pending"), "{:?}", rig.states());
    assert!(rig.texts().is_empty());

    let queue = rig.queue(&handle, "ok");
    idle(&queue);
    assert!(all(&rig, "extracted"), "{:?}", rig.states());
}

#[test]
fn a_crash_on_the_file_costs_that_row_and_an_unconfinable_worker_turns_the_queue_off() {
    let rig = Rig::new(FILES);
    let handle = rig.index();
    let queue = rig.queue(&handle, "unconfinable");
    idle(&queue);
    assert_eq!(queue.off(), Some(OffReason::ConfinementUnavailable));
    assert_eq!(queue.in_flight(), 0);
    queue.shutdown();
    assert!(all(&rig, "pending"), "{:?}", rig.states());

    let queue = rig.queue(&handle, "crash");
    idle(&queue);
    assert!(all(&rig, "failed"), "{:?}", rig.states());
    assert!(
        rig.states()
            .iter()
            .all(|(_, _, error)| error.as_deref() == Some("crashed"))
    );
}

/// The real PDF worker (#257) through the queue: its pages become searchable rows, and
/// a format whose worker is not installed is `unavailable` (FR-BIN-06, FR-BIN-10).
#[test]
fn a_pdf_becomes_searchable_page_by_page() {
    let rig = Rig::new(&[("b.csv", "one\n")]);
    std::fs::write(
        rig.vault.root().join("three.pdf"),
        include_bytes!("../../../crates/serat-extract-worker/tests/fixtures/three-pages.pdf"),
    )
    .expect("fixture");
    let workers = rig.dir.path().join("installed");
    std::fs::create_dir(&workers).expect("workers");
    std::os::unix::fs::symlink(
        worker_binary("serat-extract-pdf"),
        workers.join("serat-extract-pdf"),
    )
    .expect("link");

    let handle = rig.index();
    let queue = rig.queue_over(&handle, workers);
    idle(&queue);
    let states: Vec<_> = rig.states().into_iter().map(|(p, s, _)| (p, s)).collect();
    assert_eq!(
        states,
        [
            ("b.csv".to_owned(), "unavailable".to_owned()),
            ("three.pdf".to_owned(), "extracted".to_owned())
        ]
    );
    let conn = Connection::open(serat_index::index_path(&rig.serat())).expect("open");
    let locator: String = conn
        .query_row(
            "SELECT b.locator FROM blocks_fts JOIN blocks b ON b.id = blocks_fts.rowid
              WHERE blocks_fts MATCH 'quick'",
            [],
            |row| row.get(0),
        )
        .expect("a hit");
    assert_eq!(locator, "p:1");
}

/// ADR-0024 Amendment 3: after a rebuild, cached text needs no worker.
#[test]
fn cached_text_is_served_with_the_worker_absent() {
    let rig = Rig::new(FILES);
    let handle = rig.index();
    let queue = rig.queue(&handle, "ok");
    idle(&queue);
    queue.shutdown();
    let first = rig.texts();
    handle.close().expect("close");

    std::fs::remove_file(serat_index::index_path(&rig.serat())).expect("delete the index");
    let handle = rig.index();
    let none = rig.dir.path().join("no-workers");
    std::fs::create_dir(&none).expect("dir");
    let queue = rig.queue_over(&handle, none);
    idle(&queue);
    assert!(all(&rig, "extracted"), "{:?}", rig.states());
    assert_eq!(rig.texts(), first);
}

/// ADR-0024 Amendment 3: an uncached row that returns `Off` does not take the cached
/// one after it with it.
#[test]
fn cached_text_is_served_while_extraction_is_off() {
    let rig = Rig::new(&[("b.csv", "one\ntwo\n")]);
    let handle = rig.index();
    let queue = rig.queue(&handle, "ok");
    idle(&queue);
    queue.shutdown();
    let first = rig.texts();
    handle.close().expect("close");

    // Ahead of the cached one in the rebuilt index.
    std::fs::write(rig.vault.root().join("a.pdf"), "new\n").expect("asset");
    std::fs::remove_file(serat_index::index_path(&rig.serat())).expect("delete the index");
    let handle = rig.index();
    let queue = rig.queue(&handle, "unconfinable");
    idle(&queue);
    assert_eq!(queue.off(), Some(OffReason::ConfinementUnavailable));
    let states: Vec<_> = rig.states().into_iter().map(|(_, s, _)| s).collect();
    assert_eq!(states, ["pending", "extracted"]);
    assert_eq!(rig.texts(), first);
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

/// The smallest document of each zipped format that says `phrase`.
fn documents() -> [(&'static str, Vec<u8>); 4] {
    let docx = package(&[(
        "word/document.xml",
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>walnut ledger</w:t></w:r></w:p></w:body></w:document>"#,
    )]);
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
    [
        ("d.docx", docx),
        ("e.xlsx", xlsx),
        ("f.pptx", pptx),
        ("g.epub", epub),
    ]
}

/// Task #363's end to end: every format's real worker, through the queue, found by
/// search with the kind of locator its format has (FR-NAV-08, FR-BIN-05, FR-BIN-06).
#[test]
fn a_phrase_in_each_format_is_found_with_its_locator_kind() {
    let rig = Rig::new(&[
        ("b.csv", "name,note\nmarble,quarry\n"),
        (
            "h.eml",
            "From: a@example.com\r\nSubject: hello\r\n\r\nviolet tariff\r\n",
        ),
    ]);
    let mut files = documents().to_vec();
    files.push((
        "a.pdf",
        include_bytes!("../../../crates/serat-extract-worker/tests/fixtures/three-pages.pdf")
            .to_vec(),
    ));
    for (name, bytes) in files {
        std::fs::write(rig.vault.root().join(name), bytes).expect("asset");
    }
    let workers = rig.dir.path().join("installed");
    std::fs::create_dir(&workers).expect("workers");
    for format in Format::ALL {
        let name = format.worker_name();
        std::os::unix::fs::symlink(worker_binary(&name), workers.join(&name)).expect("link");
    }

    let handle = rig.index();
    let queue = rig.queue_over(&handle, workers);
    idle(&queue);
    assert!(all(&rig, "extracted"), "{:?}", rig.states());

    let reader = Reader::open(&serat_index::index_path(&rig.serat())).expect("reader");
    type Kind = fn(&Locator) -> bool;
    let cases: [(&str, &str, Kind); 7] = [
        ("\"quick brown fox\"", "a.pdf", |l| {
            matches!(l, Locator::Page { page: 1 })
        }),
        ("\"marble quarry\"", "b.csv", |l| {
            matches!(l, Locator::Cells { sheet: None, .. })
        }),
        ("\"walnut ledger\"", "d.docx", |l| {
            matches!(l, Locator::Section { .. })
        }),
        (
            "\"copper invoice\"",
            "e.xlsx",
            |l| matches!(l, Locator::Cells { sheet: Some(sheet), .. } if sheet == "Data"),
        ),
        ("\"granite roadmap\"", "f.pptx", |l| {
            matches!(l, Locator::Slide { slide: 1 })
        }),
        ("\"saffron harbour\"", "g.epub", |l| {
            matches!(l, Locator::Section { section: 1 })
        }),
        ("\"violet tariff\"", "h.eml", |l| {
            matches!(l, Locator::Section { section: 1 })
        }),
    ];
    for (query, path, kind) in cases {
        let outcome = reader.search(query, 0, 50).expect("search");
        let SearchOutcome::Hits(hits) = outcome else {
            panic!("{query}: {outcome:?}");
        };
        assert_eq!(hits.len(), 1, "{query}: {hits:#?}");
        assert_eq!(hits[0].path, path, "{query}");
        let Some(HitLocation::Asset(at)) = &hits[0].location else {
            panic!("{query}: {:?}", hits[0].location);
        };
        let locator: Locator = at.locator.parse().expect("a locator");
        assert!(kind(&locator), "{query}: {}", at.locator);
    }
}
