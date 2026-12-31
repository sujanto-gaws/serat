//! R1 over text extracted from binaries (task #363; FR-NAV-08, FR-BIN-06, FR-STR-03,
//! FR-BIN-02; architecture §4.5): a rebuilt index, its text written by the extraction
//! queue from a stub extractor, read back through `Reader::search`.

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use serat_core::{
    AssetExtractor, ContentHash, ExtractedBlock, ExtractionOutcome, ExtractorVersion, IndexOp,
    IndexWriter, NoteKind, NoteMeta, VaultPath,
};
use serat_index::read::HitKind;
use serat_index::{
    ExtractionQueue, HitLocation, IndexHandle, QueueOptions, Reader, SearchHit, SearchOutcome,
    index_path, rebuild,
};
use support::{FakeVault, LineParser};

const VERSION: ExtractorVersion = ExtractorVersion {
    name: "pdf",
    version: 1,
};

/// Page `n` of a path holds the nth text given for it.
struct Stub(HashMap<&'static str, Vec<String>>);

impl AssetExtractor for Stub {
    fn claims(&self, mime: &str) -> Option<ExtractorVersion> {
        (mime == "application/pdf").then_some(VERSION)
    }

    fn extract(&self, path: &VaultPath, _: ContentHash) -> ExtractionOutcome {
        let pages = self.0.get(path.as_str()).cloned().unwrap_or_default();
        ExtractionOutcome::Extracted {
            extractor: VERSION,
            extracted_at: 1,
            page_count: u32::try_from(pages.len()).ok(),
            needs_ocr: false,
            truncated: false,
            blocks: Box::new((1..).zip(pages).map(|(page, text)| {
                Ok(ExtractedBlock {
                    kind: "para",
                    heading_level: None,
                    text,
                    locator: format!("p:{page}"),
                    heading_path: vec!["Terms".to_owned()],
                })
            })),
        }
    }

    fn is_current(&self, _: &str, _: ContentHash) -> bool {
        true
    }

    fn shutdown(&self) {}
}

struct Rig {
    reader: Reader,
    queue: Option<ExtractionQueue>,
    handle: IndexHandle,
    _dir: tempfile::TempDir,
}

/// Rebuild `files`, give the fields, then extract: `pages` is what each binary holds.
fn rig(
    files: &[(&str, &str)],
    fields: &[(&str, &str, &str)],
    pages: &[(&'static str, &[&str])],
) -> Rig {
    let dir = tempfile::tempdir().expect("temp");
    let serat = dir.path().join(".serat");
    rebuild(
        &FakeVault::with(files),
        &LineParser::default(),
        Path::new("/vault"),
        &serat,
    )
    .expect("rebuild");
    // Frontmatter rows, which the line-based test parser cannot make.
    let conn = Connection::open(index_path(&serat)).expect("open");
    for (note, key, value) in fields {
        let changed = conn
            .execute(
                "INSERT INTO fields (note_id, block_id, key, val_text, lit_kind, source, on_task)
                 SELECT id, NULL, ?2, ?3, 'text', 'frontmatter', 0 FROM notes WHERE path = ?1",
                params![note, key, value],
            )
            .expect("field");
        assert_eq!(changed, 1, "{note}");
    }
    drop(conn);
    let handle = IndexHandle::open(&serat).expect("index");
    let stub = Stub(
        pages
            .iter()
            .map(|(path, texts)| (*path, texts.iter().map(|t| (*t).to_owned()).collect()))
            .collect(),
    );
    let queue = ExtractionQueue::start(
        handle.index_dir(),
        handle.writer(),
        Arc::new(stub),
        QueueOptions::default(),
    )
    .expect("queue");
    let started = Instant::now();
    while !queue.is_idle() {
        assert!(started.elapsed() < Duration::from_secs(20), "not idle");
        std::thread::sleep(Duration::from_millis(5));
    }
    let reader = Reader::open(&index_path(&serat)).expect("reader");
    Rig {
        reader,
        queue: Some(queue),
        handle,
        _dir: dir,
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // Before the handle's writer goes.
        if let Some(queue) = self.queue.take() {
            queue.shutdown();
        }
    }
}

impl Rig {
    fn page(&self, query: &str, offset: u32, limit: u16) -> Vec<SearchHit> {
        match self.reader.search(query, offset, limit).expect("search") {
            SearchOutcome::Hits(hits) => hits,
            other => panic!("{query:?}: {other:?}"),
        }
    }

    fn hits(&self, query: &str) -> Vec<SearchHit> {
        self.page(query, 0, 50)
    }
}

fn locator(hit: &SearchHit) -> &str {
    match &hit.location {
        Some(HitLocation::Asset(at)) => &at.locator,
        other => panic!("not an asset location: {other:?} in {hit:?}"),
    }
}

/// `(path, sidecar, location is in a Markdown file)`, in a fixed order.
fn rows(hits: &[SearchHit]) -> Vec<(&str, Option<&str>, bool)> {
    let mut rows: Vec<_> = hits
        .iter()
        .map(|h| {
            (
                h.path.as_str(),
                h.sidecar_path.as_deref(),
                matches!(h.location, Some(HitLocation::Note(_))),
            )
        })
        .collect();
    rows.sort_unstable();
    rows
}

#[test]
fn an_extracted_phrase_is_returned_with_its_locator() {
    let rig = rig(
        &[("40/x.pdf", "%PDF")],
        &[],
        &[(
            "40/x.pdf",
            &["cover sheet", "the supplier shall indemnify the buyer"],
        )],
    );
    let hits = rig.hits("\"shall indemnify\"");
    assert_eq!(hits.len(), 1, "{hits:#?}");
    let hit = &hits[0];
    assert_eq!(
        (hit.path.as_str(), hit.kind, hit.mime.as_deref()),
        ("40/x.pdf", HitKind::Asset, Some("application/pdf"))
    );
    assert_eq!(hit.sidecar_path, None);
    assert_eq!(locator(hit), "p:2");
    let Some(HitLocation::Asset(at)) = &hit.location else {
        unreachable!()
    };
    assert_eq!(at.heading_path.as_deref(), Some("Terms"));
    let snippet = hit.snippet.as_deref().expect("snippet");
    assert!(snippet.contains("\u{2}shall indemnify\u{3}"), "{snippet:?}");
    assert!(hit.rank.is_some() && hit.indexed.is_some());
}

#[test]
fn notes_and_assets_are_ranked_and_paged_in_one_list() {
    // The shorter a block and the more often it says the word, the better it ranks, so
    // notes and pages alternate.
    let rig = rig(
        &[
            ("a.md", "zebra zebra zebra zebra\n"),
            ("b.md", "zebra zebra filler filler filler filler\n"),
            (
                "c.md",
                "unrelated words here so that the term is worth something\n",
            ),
            ("x.pdf", "%PDF"),
        ],
        &[],
        &[(
            "x.pdf",
            &[
                "zebra zebra zebra filler",
                "zebra filler filler filler filler filler filler filler filler",
                "nothing of it on this page at all",
                "nor on this one",
            ],
        )],
    );
    let all = rig.hits("zebra");
    let order: Vec<&str> = all.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(order, ["a.md", "x.pdf", "b.md", "x.pdf"], "{all:#?}");
    let ranks: Vec<f64> = all.iter().map(|h| h.rank.expect("rank")).collect();
    assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{ranks:?}");
    let mut paged = rig.page("zebra", 0, 3);
    paged.extend(rig.page("zebra", 3, 3));
    assert_eq!(paged, all);
}

fn contracts() -> Rig {
    rig(
        &[
            ("40/c.pdf", "%PDF"),
            ("40/c.pdf.md", "# Lease\ntype:: contract\nindemnity cover\n"),
            ("40/other.pdf", "%PDF"),
            ("40/plain.md", "# Plain\nindemnity mentioned\n"),
        ],
        &[("40/c.pdf.md", "client", "Acme")],
        &[
            ("40/c.pdf", &["the indemnity is unlimited"]),
            ("40/other.pdf", &["another indemnity"]),
        ],
    )
}

/// The sidecar's block and the asset's own are two places, so two rows, both under the
/// asset's path and title.
#[test]
fn a_sidecar_hit_and_an_asset_hit_are_two_rows() {
    let rig = contracts();
    let hits = rig.hits("indemnity");
    assert_eq!(
        rows(&hits),
        [
            ("40/c.pdf", None, false),
            ("40/c.pdf", Some("40/c.pdf.md"), true),
            ("40/other.pdf", None, false),
            ("40/plain.md", None, true),
        ]
    );
    let of_contract: Vec<_> = hits.iter().filter(|h| h.path == "40/c.pdf").collect();
    for hit in &of_contract {
        assert_eq!(hit.kind, HitKind::Asset);
        assert_eq!(hit.mime.as_deref(), Some("application/pdf"));
        assert!(hit.title.is_some(), "the sidecar's title: {hit:?}");
    }
    assert_eq!(of_contract[0].title, of_contract[1].title);
}

#[test]
fn a_property_filter_reaches_the_asset_through_its_sidecar() {
    let rig = contracts();
    for query in ["indemnity [type:contract]", "indemnity [client:acme]"] {
        assert_eq!(
            rows(&rig.hits(query)),
            [
                ("40/c.pdf", None, false),
                ("40/c.pdf", Some("40/c.pdf.md"), true),
            ],
            "{query}"
        );
    }
    // A word that is only in the binary.
    let hits = rig.hits("unlimited [type:contract]");
    assert_eq!(rows(&hits), [("40/c.pdf", None, false)]);
    assert!(rig.hits("indemnity [client:nobody]").is_empty());
}

#[test]
fn a_replaced_asset_no_longer_matches_its_old_text() {
    let mut rig = rig(
        &[("x.pdf", "%PDF")],
        &[],
        &[("x.pdf", &["the obsolete clause"])],
    );
    assert_eq!(rig.hits("obsolete").len(), 1);
    // No queue now: the new content is not extracted, and the old text must not stay.
    rig.queue.take().expect("queue").shutdown();
    let writer = rig.handle.writer();
    writer
        .submit(IndexOp::UpsertAsset {
            meta: NoteMeta {
                path: VaultPath::new("x.pdf").expect("path"),
                hash: ContentHash::from_bytes([9; 32]),
                kind: NoteKind::Asset,
                size: 1,
                mtime_ms: 1,
            },
        })
        .expect("submit");
    writer.flush().expect("flush");
    assert!(rig.hits("obsolete").is_empty());
}
