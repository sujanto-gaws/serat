//! The front half of the search chain over extracted text (tasks #363 and #364, with
//! `app/src/AppSearchChain.test.ts` as the back half): files on disk, the real format
//! workers under confinement, the index, and `AppState`'s answers serialised as the
//! webview gets them. FR-NAV-08, FR-BIN-05, FR-BIN-06, NFR-SEC-03, US-06; ADR-0024.
//! Test cases TC-199 to TC-204.
//!
//! The answers are committed to `app/src/searchChain.answers.json`, which the front-end
//! test reads and nothing else writes. This test fails when what it gets differs from
//! that file, so the two halves cannot drift apart. After an intended change:
//! `SERAT_BLESS=1 cargo test -p serat-app --test search_chain`.
#![cfg(target_os = "linux")]
// Writes here make the fixtures; reads are of the index and the committed answers
// (clippy.toml).
#![allow(clippy::disallowed_methods)]

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use serat_app::cli::Boot;
use serat_app::index::HandleEpoch;
use serat_app::ipc::{AssetArgs, IndexState, OpenVaultArgs, ReadFileArgs, SearchArgs};
use serat_app::reads::{self, SearchSlot, StatResult};
use serat_app::settings::Settings;
use serat_app::startup::Startup;
use serat_app::state::AppState;
use serat_extract::contract::Format;
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const WAIT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Fixtures. All made up.
// ---------------------------------------------------------------------------

fn archive(parts: &[(&str, String)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, data) in parts {
        zip.start_file(*name, options).expect("entry");
        zip.write_all(data.as_bytes()).expect("data");
    }
    zip.finish().expect("zip").into_inner()
}

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// `(row number, cells)`.
type Rows = Vec<(u32, Vec<String>)>;

/// A workbook of these sheets: name and rows.
fn xlsx(sheets: &[(&str, Rows)]) -> Vec<u8> {
    let ns = format!(
        r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{REL}""#
    );
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut listed = String::new();
    let mut rels = String::new();
    for (n, (name, rows)) in sheets.iter().enumerate() {
        listed += &format!(r#"<sheet name="{name}" sheetId="{n}" r:id="r{n}"/>"#);
        rels += &format!(
            r#"<Relationship Id="r{n}" Type="{REL}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        );
        let data: String = rows
            .iter()
            .map(|(number, cells)| {
                let cells: String = cells
                    .iter()
                    .map(|text| format!(r#"<c t="inlineStr"><is><t>{text}</t></is></c>"#))
                    .collect();
                format!(r#"<row r="{number}">{cells}</row>"#)
            })
            .collect();
        parts.push((
            format!("xl/worksheets/sheet{n}.xml"),
            format!("<worksheet {ns}><sheetData>{data}</sheetData></worksheet>"),
        ));
    }
    parts.push((
        "xl/workbook.xml".into(),
        format!("<workbook {ns}><sheets>{listed}</sheets></workbook>"),
    ));
    parts.push((
        "xl/_rels/workbook.xml.rels".into(),
        format!("<Relationships>{rels}</Relationships>"),
    ));
    let parts: Vec<(&str, String)> = parts.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    archive(&parts)
}

fn docx(body: &str) -> Vec<u8> {
    let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    archive(&[(
        "word/document.xml",
        format!("<w:document {ns}><w:body>{body}</w:body></w:document>"),
    )])
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn heading(level: u8, text: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading{level}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
    )
}

/// A deck of one title-less text box per slide.
fn pptx(slides: &[&str]) -> Vec<u8> {
    let ns = format!(
        r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}""#
    );
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut ids = String::new();
    let mut rels = String::new();
    for (n, text) in slides.iter().enumerate() {
        let n = n + 1;
        ids += &format!(r#"<p:sldId id="{}" r:id="rId{n}"/>"#, 255 + n);
        rels += &format!(
            r#"<Relationship Id="rId{n}" Type="{REL}/slide" Target="slides/slide{n}.xml"/>"#
        );
        parts.push((
            format!("ppt/slides/slide{n}.xml"),
            format!(
                "<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"
            ),
        ));
    }
    parts.push((
        "ppt/presentation.xml".into(),
        format!("<p:presentation {ns}><p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"),
    ));
    parts.push((
        "ppt/_rels/presentation.xml.rels".into(),
        format!("<Relationships>{rels}</Relationships>"),
    ));
    let parts: Vec<(&str, String)> = parts.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    archive(&parts)
}

fn epub(bodies: &[&str]) -> Vec<u8> {
    let mut parts: Vec<(String, String)> = vec![("mimetype".into(), "application/epub+zip".into())];
    let mut manifest = String::new();
    let mut spine = String::new();
    for (n, body) in bodies.iter().enumerate() {
        let n = n + 1;
        manifest +=
            &format!(r#"<item id="c{n}" href="c{n}.xhtml" media-type="application/xhtml+xml"/>"#);
        spine += &format!(r#"<itemref idref="c{n}"/>"#);
        parts.push((
            format!("OEBPS/c{n}.xhtml"),
            format!(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title></title></head><body>{body}</body></html>"#
            ),
        ));
    }
    parts.push((
        "META-INF/container.xml".into(),
        r#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.into(),
    ));
    parts.push((
        "OEBPS/book.opf".into(),
        format!(
            r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
        ),
    ));
    let parts: Vec<(&str, String)> = parts.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    archive(&parts)
}

const EML: &str = "From: ayu@example.org\r\nTo: budi@example.org\r\nSubject: Rapat pagi\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nBring the plan.\r\n--b\r\nContent-Type: text/plain\r\n\r\nThe candlenut order is late.\r\n--b--\r\n";

/// Sixty rows of two cells, `needle` in row 55.
fn sixty(needle: &str) -> Rows {
    (1..=60)
        .map(|n| {
            let second = if n == 55 {
                needle.to_owned()
            } else {
                format!("v{n}")
            };
            (n, vec![format!("k{n}"), second])
        })
        .collect()
}

fn text_row(number: u32, cells: &[&str]) -> (u32, Vec<String>) {
    (number, cells.iter().map(|c| (*c).to_owned()).collect())
}

/// Bytes that are one token, far past the snippet's 1 KiB.
fn huge(letter: char) -> String {
    letter.to_string().repeat(5000)
}

/// 118 letters, then an override and a zero-width space either side of the 120th
/// character, where the front end cuts.
fn hidden_at_the_cut() -> String {
    format!("{}\u{202E}\u{200B}\u{2066}txt.exe", "a".repeat(118))
}

/// A three-byte override across the 255th byte, where the worker cuts a sheet name.
fn override_at_the_worker_cut() -> String {
    format!("{}\u{202E}tail", "b".repeat(253))
}

const SHORT_HIDDEN: &str = "Q3\u{202E}xslx\u{200B}\u{E0041}\u{AD}\u{2066}end";

/// Three headings of about 250 bytes each: the joined path passes the 512 bytes
/// serat-app sends, with a two-byte letter across that byte.
fn hostile_docx() -> Vec<u8> {
    let first = format!("{}\u{202E}\u{200B}{}", "h".repeat(118), "h".repeat(120));
    let second = "é".repeat(125);
    let third = "é".repeat(125);
    docx(&format!(
        "{}{}{}{}",
        heading(1, &first),
        heading(2, &second),
        heading(3, &third),
        paragraph("The warranty lapses.")
    ))
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    let zed = huge('z');
    let kew = huge('q');
    let long = "S".repeat(600);
    let pdf = include_bytes!("../../serat-extract-worker/tests/fixtures/three-pages.pdf");
    vec![
        // TC-199.
        (
            "hostile.xlsx",
            xlsx(&[(&long, vec![text_row(1, &[&zed, "indemnity clause"])])]),
        ),
        (
            "hostile.csv",
            format!("one,two\n{kew},covenant clause\n").into_bytes(),
        ),
        ("hostile.docx", hostile_docx()),
        // TC-200: the names differ only after their 600th byte.
        (
            "twins.xlsx",
            xlsx(&[
                (
                    &format!("{long}-one"),
                    vec![text_row(1, &["saffron first", "x"])],
                ),
                (
                    &format!("{long}-two"),
                    vec![text_row(10, &["saffron second", "y"])],
                ),
            ]),
        ),
        // TC-201.
        ("pantry.md", b"# Pantry\n\ncinnamon in a note\n".to_vec()),
        ("pantry.csv", b"item,qty\ncinnamon,2\n".to_vec()),
        // TC-202 (and the PDF of TC-204).
        ("report.pdf", pdf.to_vec()),
        (
            "report.pdf.md",
            "# Report\n\nOpening words, café.\n\nThe form is signed by Ayu.\n"
                .as_bytes()
                .to_vec(),
        ),
        // TC-203.
        (
            "hidden.xlsx",
            xlsx(&[
                (&hidden_at_the_cut(), vec![text_row(1, &["vanilla", "1"])]),
                (
                    &override_at_the_worker_cut(),
                    vec![text_row(1, &["pandan", "1"])],
                ),
                (SHORT_HIDDEN, vec![text_row(1, &["clove", "1"])]),
            ]),
        ),
        // TC-204.
        (
            "talk.pptx",
            pptx(&["Opening slide.", "Where the galangal grows."]),
        ),
        ("stock.xlsx", xlsx(&[("Stock", sixty("nutmeg"))])),
        (
            "list.csv",
            sixty("turmeric")
                .iter()
                .map(|(_, cells)| cells.join(",") + "\n")
                .collect::<String>()
                .into_bytes(),
        ),
        (
            "letter.docx",
            docx(&format!(
                "{}{}{}{}",
                heading(1, "Greeting"),
                paragraph("Hello."),
                heading(1, "Kitchen"),
                paragraph("Buy lemongrass.")
            )),
        ),
        (
            "book.epub",
            epub(&[
                "<h1>One</h1><p>Nothing yet.</p>",
                "<h1>Two</h1><p>A tamarind tree.</p>",
            ]),
        ),
        ("mail.eml", EML.as_bytes().to_vec()),
    ]
}

/// `(case, query, hits)`.
fn queries() -> Vec<(&'static str, String, usize)> {
    let one = |case, query: &str| (case, query.to_owned(), 1);
    vec![
        one("xlsx_beside_huge_word", "indemnity"),
        ("xlsx_huge_word", huge('z'), 1),
        one("csv_beside_huge_word", "covenant"),
        ("csv_huge_word", huge('q'), 1),
        one("docx_huge_headings", "warranty"),
        ("twin_sheets", "saffron".to_owned(), 2),
        ("note_and_binary", "cinnamon".to_owned(), 2),
        ("sidecar_and_asset", "form".to_owned(), 2),
        one("hidden_at_cut", "vanilla"),
        one("override_at_worker_cut", "pandan"),
        one("hidden_short", "clove"),
        one("pdf", "Third"),
        one("pptx", "galangal"),
        one("xlsx", "nutmeg"),
        one("csv", "turmeric"),
        one("docx", "lemongrass"),
        one("epub", "tamarind"),
        one("eml_part", "candlenut"),
        ("eml_message", "Rapat".to_owned(), 1),
    ]
}

// ---------------------------------------------------------------------------
// The run.
// ---------------------------------------------------------------------------

/// A directory with every format's real worker in it, built now.
fn workers(into: &Path) -> PathBuf {
    let dir = into.join("workers");
    std::fs::create_dir(&dir).expect("workers");
    let mut build = Command::new(env!("CARGO"));
    build
        .args(["build", "-p", "serat-extract-worker", "--bins"])
        .arg("--message-format=json")
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let out = build.output().expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let built: HashMap<String, String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|m| {
            Some((
                m["target"]["name"].as_str()?.to_owned(),
                m["executable"].as_str()?.to_owned(),
            ))
        })
        .collect();
    for format in Format::ALL {
        let name = format.worker_name();
        std::os::unix::fs::symlink(&built[&name], dir.join(&name)).expect("link");
    }
    dir
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the index has `name`'s text: extracted for a binary, blocks for a note.
fn indexed(vault: &Path, name: &str) -> bool {
    let db = vault.join(".serat/index.db");
    let Ok(conn) = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    let sql = if name.ends_with(".md") {
        "SELECT count(*) > 0 FROM blocks b JOIN notes n ON n.id = b.note_id WHERE n.path = ?1"
    } else {
        "SELECT count(*) > 0 FROM assets a JOIN notes n ON n.id = a.note_id
          WHERE n.path = ?1 AND a.extract_state = 'extracted'"
    };
    conn.query_row(sql, [name], |row| row.get(0))
        .unwrap_or(false)
}

fn args(query: &str) -> SearchArgs {
    SearchArgs {
        query: query.to_owned(),
        offset: 0,
        limit: 50,
    }
}

fn items(answer: &Value) -> &[Value] {
    assert_eq!(answer["kind"], "ready", "{answer}");
    assert_eq!(answer["value"]["kind"], "hits", "{answer}");
    answer["value"]["items"].as_array().expect("hits")
}

/// `AppState::search`, repeated until the stat phase reached every hit: on a loaded
/// machine its 50 ms can run out, and that answer is TC-201's, made on purpose below.
fn search(state: &AppState, query: &str) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        let answer =
            serde_json::to_value(state.search(args(query)).expect("search")).expect("serialises");
        if items(&answer)
            .iter()
            .all(|hit| hit.get("changed_since_indexed").is_some())
        {
            return answer;
        }
        assert!(Instant::now() < deadline, "never stat-ed: {query}");
    }
}

/// The stat phase with its time already gone. A copy of `AppState::search`'s steps,
/// with [`reads::STAT_DEADLINE`] replaced by nothing; not that method itself.
fn search_out_of_time(root: &Path, query: &str) -> Value {
    let slot = SearchSlot::new(HandleEpoch::default());
    let ready = IndexState::Ready { note_count: 0 };
    let answer = reads::read_when_ready(ready, root, Some(&slot), |reader| {
        reader.search(query, 0, 50).map(|outcome| {
            let stat = reads::budgeted_stat(Duration::ZERO, || false, |_| StatResult::Got(0, 0));
            reads::map_outcome(outcome, &stat)
        })
    });
    serde_json::to_value(answer).expect("serialises")
}

/// Block ids are the index's row numbers: renumbered by first appearance, so the
/// committed file does not depend on how many rows came and went before.
fn renumber(value: &mut Value, ids: &mut HashMap<i64, i64>) {
    match value {
        Value::Object(map) => {
            if let Some(id) = map.get("block_id").and_then(Value::as_i64) {
                let next = i64::try_from(ids.len()).expect("few") + 1;
                map.insert("block_id".into(), json!(*ids.entry(id).or_insert(next)));
            }
            map.values_mut().for_each(|v| renumber(v, ids));
        }
        Value::Array(all) => all.iter_mut().for_each(|v| renumber(v, ids)),
        _ => {}
    }
}

fn location(hit: &Value) -> &Value {
    &hit["location"]
}

fn snippet(hit: &Value) -> &str {
    hit["snippet"].as_str().expect("a snippet")
}

/// The text between the first pair of match delimiters.
fn marked(snippet: &str) -> &str {
    let from = snippet.find('\u{2}').expect("a match") + 1;
    let to = from + snippet[from..].find('\u{3}').expect("closed");
    &snippet[from..to]
}

/// What the answers must say, whatever the committed file says.
fn check(cases: &BTreeMap<&str, Value>) {
    let only = |case: &str| items(&cases[case]["answer"])[0].clone();
    let cells = |hit: &Value| {
        let at = &location(hit)["locator"];
        assert_eq!(at["kind"], "cells", "{hit}");
        (
            at["sheet"].as_str().map(str::to_owned),
            at["range"].as_str().expect("range").to_owned(),
        )
    };

    // TC-199: cut to 1 KiB around the match, on a character, the highlight closed.
    for (case, word, sheet) in [
        (
            "xlsx_beside_huge_word",
            "indemnity".to_owned(),
            Some("S".repeat(255)),
        ),
        ("csv_beside_huge_word", "covenant".to_owned(), None),
    ] {
        let hit = only(case);
        assert!(
            snippet(&hit).len() <= 1024,
            "{case}: {}",
            snippet(&hit).len()
        );
        assert!(snippet(&hit).starts_with('\u{2026}'), "{case}: not cut");
        assert_eq!(marked(snippet(&hit)), word, "{case}");
        assert_eq!(cells(&hit).0, sheet, "{case}");
    }
    for (case, letter) in [("xlsx_huge_word", 'z'), ("csv_huge_word", 'q')] {
        let hit = only(case);
        assert!(
            snippet(&hit).len() <= 1024,
            "{case}: {}",
            snippet(&hit).len()
        );
        let run = marked(snippet(&hit));
        assert!(
            run.len() > 500 && run.chars().all(|c| c == letter),
            "{case}"
        );
    }
    assert_eq!(cells(&only("xlsx_huge_word")).1, "A1:B1");
    assert_eq!(cells(&only("csv_huge_word")).1, "A1:B2");
    let hit = only("docx_huge_headings");
    let path = location(&hit)["heading_path"].as_str().expect("headings");
    assert!((511..=512).contains(&path.len()), "{}", path.len());
    assert!(path.contains(" \u{203A} é"));

    // TC-200: two rows, two places; the two sheet names cut to the same 255 bytes, so
    // the second has its own ending (#383).
    let twins = items(&cases["twin_sheets"]["answer"]);
    let mut places: Vec<_> = twins.iter().map(cells).collect();
    places.sort();
    assert_eq!(
        places,
        [
            (Some("S".repeat(255)), "A1:B1".to_owned()),
            (Some(format!("{}~2", "S".repeat(253))), "A10:B10".to_owned()),
        ]
    );
    assert_ne!(
        location(&twins[0])["block_id"],
        location(&twins[1])["block_id"]
    );

    // TC-202: the sidecar's row at its block, the asset's at its page.
    let both = items(&cases["sidecar_and_asset"]["answer"]);
    let kind = |k: &str| {
        both.iter()
            .find(|hit| location(hit)["kind"] == k)
            .unwrap_or_else(|| panic!("no {k} row: {both:?}"))
    };
    assert_eq!(kind("note")["sidecar_path"], "report.pdf.md");
    assert_eq!(kind("note")["path"], "report.pdf");
    assert_eq!(kind("asset")["sidecar_path"], Value::Null);
    assert_eq!(location(kind("asset"))["locator"]["page"], 3);

    // TC-203: the worker's cut falls before the override, on a character boundary.
    assert_eq!(cells(&only("hidden_at_cut")).0, Some(hidden_at_the_cut()));
    assert_eq!(
        cells(&only("override_at_worker_cut")).0,
        Some("b".repeat(253))
    );
    assert_eq!(
        cells(&only("hidden_short")).0.as_deref(),
        Some(SHORT_HIDDEN)
    );

    // TC-204: one ordinary hit per format, at its place.
    for (case, locator) in [
        ("pdf", json!({"kind": "page", "page": 3})),
        ("pptx", json!({"kind": "slide", "slide": 2})),
        (
            "xlsx",
            json!({"kind": "cells", "sheet": "Stock", "range": "A51:B60"}),
        ),
        (
            "csv",
            json!({"kind": "cells", "sheet": null, "range": "A51:B60"}),
        ),
        ("docx", json!({"kind": "section", "section": 2})),
        ("epub", json!({"kind": "section", "section": 2})),
        ("eml_part", json!({"kind": "section", "section": 3})),
        ("eml_message", json!({"kind": "section", "section": 1})),
    ] {
        assert_eq!(location(&only(case))["locator"], locator, "{case}");
    }

    // Every other answer was stat-ed and found the file as indexed.
    for (case, value) in cases {
        for hit in items(&value["answer"]) {
            if *case == "out_of_time" {
                assert_eq!(hit.get("changed_since_indexed"), None, "{hit}");
            } else {
                assert_eq!(hit["changed_since_indexed"], false, "{case}: {hit}");
            }
        }
    }
    let late = items(&cases["out_of_time"]["answer"]);
    let mut kinds: Vec<_> = late.iter().map(|h| location(h)["kind"].clone()).collect();
    kinds.sort_by_key(Value::to_string);
    assert_eq!(kinds, [json!("asset"), json!("note")]);
}

fn answers_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/searchChain.answers.json")
}

#[test]
fn the_answers_the_front_end_is_tested_with_are_the_ones_the_back_end_gives() {
    let dir = tempfile::tempdir().expect("temp dir");
    let vault = dir.path().join("vault");
    std::fs::create_dir(&vault).expect("vault");
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_worker_dir(workers(dir.path()));
    state
        .open_vault(OpenVaultArgs {
            root: vault.display().to_string(),
        })
        .expect("open");
    // One at a time: the order of the rows is then the same in every run.
    for (name, bytes) in files() {
        std::fs::write(vault.join(name), bytes).expect("write");
        wait_until(name, || indexed(&vault, name));
    }
    wait_until("ready", || {
        matches!(state.index_status().state, IndexState::Ready { .. })
    });

    let mut cases: BTreeMap<&str, Value> = BTreeMap::new();
    for (case, query, hits) in queries() {
        let answer = search(&state, &query);
        assert_eq!(items(&answer).len(), hits, "{case}: {answer}");
        cases.insert(case, json!({ "query": query, "answer": answer }));
    }
    let late = search_out_of_time(&vault, "cinnamon");
    cases.insert(
        "out_of_time",
        json!({ "query": "cinnamon", "answer": late }),
    );
    check(&cases);

    // What the front end asks for when a row is opened.
    let mut assets = BTreeMap::new();
    let mut notes = BTreeMap::new();
    for case in cases.values() {
        for hit in items(&case["answer"]) {
            let note = location(hit)["kind"] == "note";
            let path = match (&hit["sidecar_path"], note) {
                (Value::String(sidecar), true) => sidecar.as_str(),
                _ => hit["path"].as_str().expect("path"),
            };
            if note {
                let mut file = serde_json::to_value(
                    state
                        .read_file(ReadFileArgs {
                            path: path.to_owned(),
                        })
                        .expect("read"),
                )
                .expect("serialises");
                file["mtime_ms"] = json!(0);
                notes.insert(path.to_owned(), file);
            } else {
                let mut info = serde_json::to_value(
                    state
                        .asset_info(AssetArgs {
                            path: path.to_owned(),
                        })
                        .expect("info"),
                )
                .expect("serialises");
                // It holds the file's mtime: a fixed one, since the viewer goes another
                // way for an answer that has none.
                if let Some(etag) = info.get_mut("etag") {
                    *etag = json!("etag");
                }
                assets.insert(path.to_owned(), info);
            }
        }
    }
    state.close_vault();

    let mut got = json!({ "cases": cases, "assets": assets, "notes": notes });
    renumber(&mut got, &mut HashMap::new());
    let path = answers_path();
    if std::env::var_os("SERAT_BLESS").is_some() {
        let text = serde_json::to_string_pretty(&got).expect("json") + "\n";
        std::fs::write(&path, text).expect("write the answers");
        return;
    }
    let committed: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).expect("the committed answers; see the file header"),
    )
    .expect("json");
    for section in ["cases", "assets", "notes"] {
        let names = |v: &Value| {
            v[section]
                .as_object()
                .expect("object")
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&got),
            names(&committed),
            "{section}: see the file header"
        );
        for name in names(&got) {
            assert_eq!(
                got[section][&name], committed[section][&name],
                "{section}.{name} differs from the committed answer: see the file header"
            );
        }
    }
}
