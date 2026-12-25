//! The supervisor and the real PPTX worker together (task #320): decks built here and
//! the hostile ones through a confined child. FR-BIN-05, FR-BIN-06, FR-BIN-07,
//! NFR-REL-03, NFR-SEC-03.
#![cfg(target_os = "linux")]

mod support;

use std::io::{Cursor, Write};
use std::sync::Arc;

use serat_core::{AssetExtractor, ExtractedBlock, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::{Limits, MAX_BLOCK_TEXT_BYTES};
use support::{Rig, Root, worker_binary};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
const TYPES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MIB: usize = 1024 * 1024;

fn archive(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, data) in parts {
        zip.start_file(*name, options).expect("entry");
        zip.write_all(data).expect("data");
    }
    zip.finish().expect("zip").into_inner()
}

fn relationship(id: &str, kind: &str, target: &str) -> String {
    format!(r#"<Relationship Id="{id}" Type="{TYPES}/{kind}" Target="{target}"/>"#)
}

fn relationships(entries: &str) -> String {
    format!("<Relationships>{entries}</Relationships>")
}

fn presentation(ids: &[String]) -> String {
    let listed: String = ids
        .iter()
        .enumerate()
        .map(|(n, id)| format!(r#"<p:sldId id="{}" r:id="{id}"/>"#, 256 + n))
        .collect();
    format!("<p:presentation {NS}><p:sldIdLst>{listed}</p:sldIdLst></p:presentation>")
}

/// A slide (`sld`) or notes (`notes`) part holding these shapes.
fn page(root: &str, attributes: &str, shapes: &str) -> String {
    format!("<p:{root} {NS} {attributes}><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:{root}>")
}

fn slide(shapes: &str) -> String {
    page("sld", "", shapes)
}

/// A shape, a placeholder of type `kind` if there is one, with these paragraphs.
fn shape(kind: Option<&str>, paragraphs: &[&str]) -> String {
    let placeholder = kind.map_or(String::new(), |k| format!(r#"<p:ph type="{k}"/>"#));
    let paragraphs: String = paragraphs
        .iter()
        .map(|text| format!("<a:p><a:r><a:t>{text}</a:t></a:r></a:p>"))
        .collect();
    format!(
        "<p:sp><p:nvSpPr><p:nvPr>{placeholder}</p:nvPr></p:nvSpPr><p:txBody>{paragraphs}</p:txBody></p:sp>"
    )
}

fn table(rows: &[&[&str]]) -> String {
    let rows: String = rows
        .iter()
        .map(|row| {
            let cells: String = row
                .iter()
                .map(|text| {
                    format!(
                        "<a:tc><a:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody></a:tc>"
                    )
                })
                .collect();
            format!("<a:tr>{cells}</a:tr>")
        })
        .collect();
    format!(
        "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
    )
}

/// The fixture deck: these slides in order, `(slide part, notes part)`, then `more`,
/// which replaces a part of the same name.
fn deck(slides: &[(String, Option<String>)], more: &[(&str, &[u8])]) -> Vec<u8> {
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut ids = Vec::new();
    let mut rels = String::new();
    for (n, (content, notes)) in slides.iter().enumerate() {
        let n = n + 1;
        ids.push(format!("rId{n}"));
        rels.push_str(&relationship(
            &format!("rId{n}"),
            "slide",
            &format!("slides/slide{n}.xml"),
        ));
        parts.push((format!("ppt/slides/slide{n}.xml"), content.clone()));
        if let Some(notes) = notes {
            parts.push((
                format!("ppt/slides/_rels/slide{n}.xml.rels"),
                relationships(&format!(
                    "{}{}",
                    relationship("l", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                    relationship(
                        "n",
                        "notesSlide",
                        &format!("../notesSlides/notesSlide{n}.xml")
                    )
                )),
            ));
            parts.push((format!("ppt/notesSlides/notesSlide{n}.xml"), notes.clone()));
        }
    }
    parts.push(("ppt/presentation.xml".to_owned(), presentation(&ids)));
    parts.push((
        "ppt/_rels/presentation.xml.rels".to_owned(),
        relationships(&rels),
    ));
    let mut all: Vec<(&str, &[u8])> = more.to_vec();
    all.extend(
        parts
            .iter()
            .filter(|(name, _)| !more.iter().any(|(given, _)| given == name))
            .map(|(name, data)| (name.as_str(), data.as_bytes())),
    );
    archive(&all)
}

fn one(shapes: &str) -> Vec<u8> {
    deck(&[(slide(shapes), None)], &[])
}

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-pptx"),
            workers.join("serat-extract-pptx"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

/// The slide count and blocks of an extraction that succeeded, and whether it was
/// truncated.
fn extracted(bytes: &[u8]) -> (u32, Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pptx", bytes);
    // A clock that a debug worker on a busy machine stays inside: what is checked
    // here is the caps.
    let patient = Limits {
        wall_clock_ms: 600_000,
        ..Limits::default()
    };
    match extractor(&rig, patient).extract(&path, hash) {
        ExtractionOutcome::Extracted {
            page_count,
            needs_ocr,
            truncated,
            blocks,
            ..
        } => {
            assert!(!needs_ocr);
            (
                page_count.expect("a slide count"),
                blocks.map(|b| b.expect("readable")).collect(),
                truncated,
            )
        }
        other => panic!("not extracted: {other:?}"),
    }
}

fn read(bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    let (_, blocks, truncated) = extracted(bytes);
    (blocks, truncated)
}

fn fails(bytes: &[u8], kind: &str) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pptx", bytes);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == kind),
        "{kind}: {outcome:?}"
    );
}

/// `(kind, locator, text)` of each block.
fn shapes(blocks: &[ExtractedBlock]) -> Vec<(&str, &str, &str)> {
    blocks
        .iter()
        .map(|b| (b.kind, b.locator.as_str(), b.text.as_str()))
        .collect()
}

#[test]
fn a_deck_is_a_title_and_a_block_for_each_slide() {
    let first = slide(&format!(
        "{}{}{}<p:grpSp>{}<p:grpSp>{}</p:grpSp></p:grpSp>{}",
        shape(Some("body"), &["First point", "Second &amp; third"]),
        shape(Some("ctrTitle"), &["Plan", "2027"]),
        table(&[&["Name", "Owner", ""], &["", "", ""], &["", "Ayu"]]),
        shape(None, &["grouped"]),
        shape(None, &["nested"]),
        shape(Some("sldNum"), &["1"]),
    ));
    let notes = page(
        "notes",
        "",
        &format!(
            "{}{}",
            shape(Some("body"), &["Say hello", "Then stop"]),
            shape(Some("sldNum"), &["1"])
        ),
    );
    let hidden = page("sld", r#"show="0""#, &shape(Some("title"), &["Secret"]));
    let secret_notes = page("notes", "", &shape(Some("body"), &["secret note"]));
    let breaks = "<p:sp><p:txBody><a:p><a:r><a:t>up</a:t></a:r><a:br/><a:r><a:t>down</a:t></a:r></a:p></p:txBody></p:sp><mc:AlternateContent><mc:Choice><p:sp><p:txBody><a:p><a:r><a:t>once</a:t></a:r></a:p></p:txBody></p:sp></mc:Choice><mc:Fallback><p:sp><p:txBody><a:p><a:r><a:t>twice</a:t></a:r></a:p></p:txBody></p:sp></mc:Fallback></mc:AlternateContent>";
    let only_title = slide(&shape(Some("title"), &["End"]));
    let file = deck(
        &[
            (first, Some(notes)),
            (hidden, Some(secret_notes)),
            (slide(breaks), None),
            (only_title, None),
        ],
        // Not listed, so not read.
        &[(
            "ppt/slides/slide9.xml",
            b"<p:sld><a:p><a:t>stray</a:t></a:p></p:sld>",
        )],
    );
    let (slides, blocks, truncated) = extracted(&file);
    assert_eq!((slides, truncated), (4, false));
    assert_eq!(
        shapes(&blocks),
        [
            ("heading", "s:1", "Plan 2027"),
            (
                "para",
                "s:1",
                "First point\nSecond & third\nName\tOwner\n\tAyu\ngrouped\nnested\n\nSay hello\nThen stop"
            ),
            ("heading", "s:2", "Secret"),
            ("para", "s:2", "secret note"),
            ("para", "s:3", "up\ndown\nonce"),
            ("heading", "s:4", "End"),
        ]
    );
    assert_eq!(blocks[0].heading_level, Some(1));
    assert_eq!(blocks[1].heading_path, ["Plan 2027"]);
    assert_eq!(blocks[3].heading_path, ["Secret"]);
    assert!(blocks[4].heading_path.is_empty());
}

/// Grouping is layout: any depth of it is read, up to the XML ceiling of 256.
#[test]
fn groups_nested_too_deeply_are_malformed() {
    let grouped = |depth: usize| {
        one(&format!(
            "{}{}{}",
            "<p:grpSp>".repeat(depth),
            shape(None, &["deep"]),
            "</p:grpSp>".repeat(depth)
        ))
    };
    let (blocks, truncated) = read(&grouped(200));
    assert_eq!((blocks[0].text.as_str(), truncated), ("deep", false));
    fails(&grouped(256), "malformed");
}

/// PowerPoint's sections list the slides a second time, inside `extLst`.
#[test]
fn sections_do_not_list_slides_again() {
    let p14 = "http://schemas.microsoft.com/office/powerpoint/2010/main";
    let listed = presentation(&["rId1".to_owned(), "rId2".to_owned()]).replace(
        "</p:presentation>",
        &format!(
            r#"<p:extLst><p:ext><p14:sectionLst xmlns:p14="{p14}"><p14:section name="s"><p14:sldIdLst><p14:sldId id="256"/><p14:sldId id="257"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>"#
        ),
    );
    let (slides, blocks, truncated) = extracted(&deck(
        &[
            (slide(&shape(None, &["one"])), None),
            (slide(&shape(None, &["two"])), None),
        ],
        &[("ppt/presentation.xml", listed.as_bytes())],
    ));
    assert_eq!((slides, truncated), (2, false));
    assert_eq!(
        shapes(&blocks),
        [("para", "s:1", "one"), ("para", "s:2", "two")]
    );
}

#[test]
fn an_id_that_names_no_slide_is_skipped_and_truncates() {
    let ids = ["layout", "rId1"].map(str::to_owned);
    let rels = relationships(&format!(
        "{}{}",
        relationship("layout", "slideLayout", "slides/slide1.xml"),
        relationship("rId1", "slide", "slides/slide1.xml")
    ));
    let (slides, blocks, truncated) = extracted(&deck(
        &[(slide(&shape(None, &["here"])), None)],
        &[
            ("ppt/presentation.xml", presentation(&ids).as_bytes()),
            ("ppt/_rels/presentation.xml.rels", rels.as_bytes()),
        ],
    ));
    assert_eq!((slides, truncated), (2, true));
    assert_eq!(shapes(&blocks), [("para", "s:2", "here")]);
}

#[test]
fn the_slide_list_orders_the_slides() {
    let parts = [
        (slide(&shape(None, &["one"])), None),
        (slide(&shape(None, &["two"])), None),
    ];
    let order = presentation(&["rId2".to_owned(), "rId1".to_owned()]);
    let (blocks, _) = read(&deck(&parts, &[("ppt/presentation.xml", order.as_bytes())]));
    assert_eq!(
        shapes(&blocks),
        [("para", "s:1", "two"), ("para", "s:2", "one")]
    );
}

#[test]
fn notes_alone_make_a_block_with_no_blank_line() {
    let notes = page("notes", "", &shape(Some("body"), &["only this"]));
    let (blocks, truncated) = read(&deck(&[(slide(""), Some(notes))], &[]));
    assert!(!truncated);
    assert_eq!(shapes(&blocks), [("para", "s:1", "only this")]);
}

#[test]
fn a_slide_that_is_not_there_keeps_its_number_and_truncates() {
    let ids = ["gone", "noid", "rId1"].map(str::to_owned);
    let rels = relationships(&format!(
        "{}{}",
        relationship("gone", "slide", "slides/missing.xml"),
        relationship("rId1", "slide", "slides/slide1.xml")
    ));
    let (slides, blocks, truncated) = extracted(&deck(
        &[(slide(&shape(None, &["here"])), None)],
        &[
            ("ppt/presentation.xml", presentation(&ids).as_bytes()),
            ("ppt/_rels/presentation.xml.rels", rels.as_bytes()),
        ],
    ));
    assert_eq!((slides, truncated), (3, true));
    assert_eq!(shapes(&blocks), [("para", "s:3", "here")]);

    // Notes named and not there.
    let rels = relationships(&relationship("n", "notesSlide", "../notesSlides/no.xml"));
    let (blocks, truncated) = read(&deck(
        &[(slide(&shape(None, &["here"])), None)],
        &[("ppt/slides/_rels/slide1.xml.rels", rels.as_bytes())],
    ));
    assert!(truncated);
    assert_eq!(blocks[0].text, "here");
}

/// Relationships are followed one step, so a loop of them is not one to walk.
#[test]
fn cyclic_relationships_end() {
    let back = relationships(&format!(
        "{}{}",
        relationship("s", "slide", "slide1.xml"),
        relationship("n", "notesSlide", "slide1.xml")
    ));
    let (blocks, truncated) = read(&deck(
        &[(slide(&shape(None, &["once"])), None)],
        &[("ppt/slides/_rels/slide1.xml.rels", back.as_bytes())],
    ));
    assert!(!truncated);
    assert_eq!(blocks[0].text, "once\n\nonce");

    let itself = relationships(&relationship("rId1", "slide", "presentation.xml"));
    let (blocks, _) = read(&deck(
        &[(slide(""), None)],
        &[("ppt/_rels/presentation.xml.rels", itself.as_bytes())],
    ));
    assert!(blocks.is_empty());
}

#[test]
fn ten_thousand_slides_are_read_and_no_more() {
    let ids: Vec<String> = vec!["rId1".to_owned(); 10_001];
    for (count, cut) in [(10_000, false), (10_001, true)] {
        let listed = presentation(&ids[..count]);
        let (slides, blocks, truncated) = extracted(&deck(
            &[(slide(&shape(None, &["x"])), None)],
            &[("ppt/presentation.xml", listed.as_bytes())],
        ));
        assert_eq!((slides as usize, truncated), (count, cut));
        assert_eq!(blocks.len(), 10_000);
        assert_eq!(blocks[9_999].locator, "s:10000");
    }
}

#[test]
fn an_oversized_run_stops_at_the_slide_ceiling() {
    let long = "word ".repeat(MIB);
    let next = slide(&shape(None, &["next"]));
    let (blocks, truncated) = read(&deck(
        &[(slide(&shape(None, &[&long])), None), (next, None)],
        &[],
    ));
    assert!(truncated);
    assert!(blocks.iter().all(|b| b.text.len() <= MAX_BLOCK_TEXT_BYTES));
    let first: usize = blocks
        .iter()
        .filter(|b| b.locator == "s:1")
        .map(|b| b.text.len())
        .sum();
    assert!((MIB - 64..=MIB).contains(&first), "{first}");
    assert_eq!(blocks.last().expect("blocks").text, "next");

    // Title, body, table and notes share the one ceiling.
    let half = "a".repeat(MIB / 2);
    let shapes = format!(
        "{}{}{}",
        shape(Some("title"), &[&half]),
        shape(None, &[&half]),
        table(&[&[&half, &half]])
    );
    let notes = page("notes", "", &shape(Some("body"), &[&half]));
    let (blocks, truncated) = read(&deck(&[(slide(&shapes), Some(notes))], &[]));
    assert!(truncated);
    let all: usize = blocks.iter().map(|b| b.text.len()).sum();
    assert!((MIB - 8..=MIB).contains(&all), "{all}");

    // Empty cells cost their tabs.
    let cells = "<a:tc/>".repeat(2 * MIB);
    let flood = format!(
        "<a:tbl><a:tr>{cells}<a:tc><a:txBody><a:p><a:r><a:t>z</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl>"
    );
    let (blocks, truncated) = read(&one(&flood));
    assert!(truncated && blocks.is_empty());
}

/// Parts that inflate far past their cap are read as far as it and no further.
#[test]
fn bombs_stop_at_the_caps() {
    let padding = "a".repeat(70 * MIB);
    let bomb = slide(&format!(
        "{}<!--{padding}-->{}",
        shape(None, &["kept"]),
        shape(None, &["lost"])
    ));
    let file = deck(&[(bomb, None)], &[]);
    assert!(file.len() < MIB);
    let (blocks, truncated) = read(&file);
    assert!(truncated);
    assert_eq!(shapes(&blocks), [("para", "s:1", "kept")]);

    // One part under very many names shares one budget.
    let padded = slide(&format!(
        "<!--{}-->{}",
        "a".repeat(20 * MIB),
        shape(None, &["x"])
    ));
    let listed = presentation(&vec!["rId1".to_owned(); 2000]);
    let (slides, blocks, truncated) = extracted(&deck(
        &[(padded, None)],
        &[("ppt/presentation.xml", listed.as_bytes())],
    ));
    assert_eq!((slides, truncated), (2000, true));
    assert!((12..=13).contains(&blocks.len()), "{}", blocks.len());

    // Relationships past 4 MiB.
    let many = relationships(&format!(
        "{}<!--{padding}-->",
        relationship("rId1", "slide", "slides/slide1.xml")
    ));
    for part in [
        "ppt/_rels/presentation.xml.rels",
        "ppt/slides/_rels/slide1.xml.rels",
    ] {
        let (blocks, truncated) = read(&deck(
            &[(slide(&shape(None, &["y"])), None)],
            &[(part, many.as_bytes())],
        ));
        assert!(truncated, "{part}");
        assert_eq!(blocks[0].text, "y");
    }
}

#[test]
fn a_doctype_or_an_entity_is_malformed() {
    for doctype in [
        r#"<!DOCTYPE p:sld [<!ENTITY x SYSTEM "file:///etc/passwd">]>"#,
        r#"<!DOCTYPE p:sld SYSTEM "http://example.invalid/a.dtd">"#,
        r#"<!DOCTYPE p:sld [<!ENTITY a "aaaaaaaaaa"><!ENTITY x "&a;&a;&a;&a;&a;&a;&a;&a;">]>"#,
        "",
    ] {
        let hostile = format!("{doctype}{}", slide(&shape(None, &["&x;"])));
        fails(&deck(&[(hostile.clone(), None)], &[]), "malformed");
        // In the notes too.
        fails(&deck(&[(slide(""), Some(hostile))], &[]), "malformed");
    }
}

#[test]
fn a_broken_package_is_said_to_be() {
    let whole = one(&shape(None, &["some text"]));
    for length in [0, 3, 30, whole.len() / 2, whole.len() - 1] {
        fails(&whole[..length], "malformed");
    }
    fails(b"not a zip at all", "malformed");
    let cut = format!("<p:sld><p:cSld>{}", shape(None, &["a"]));
    let deep = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
    for part in [cut.as_str(), "<p></c>", &deep] {
        fails(&deck(&[(part.to_owned(), None)], &[]), "malformed");
    }
}

#[test]
fn what_is_not_a_presentation_is_unsupported_or_encrypted() {
    fails(&archive(&[("readme.txt", b"hello")]), "unsupported");
    fails(&archive(&[]), "unsupported");
    // The slides are there and presentation.xml is not.
    let part = slide(&shape(None, &["a"]));
    fails(
        &archive(&[("ppt/slides/slide1.xml", part.as_bytes())]),
        "unsupported",
    );
    fails(
        &archive(&[("ppt/presentation.xml", b"<workbook/>")]),
        "unsupported",
    );
    let mut ole = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
    ole.resize(4096, 0);
    fails(&ole, "encrypted");
}

#[test]
fn of_two_entries_with_one_name_the_last_wins() {
    // The extra parts are written first, so `slidf1` comes before the deck's own slide.
    let first = slide(&shape(None, &["first"]));
    let mut bytes = deck(
        &[(slide(&shape(None, &["last"])), None)],
        &[
            ("ppt/slides/slidf1.xml", first.as_bytes()),
            ("/ppt/slides/slide1.xml", b"absolute"),
            ("../ppt/slides/slide1.xml", b"parent"),
        ],
    );
    // The writer refuses a second entry of one name, so it is renamed afterwards, in
    // its own header and in the central directory.
    let (from, to) = (b"ppt/slides/slidf1.xml", b"ppt/slides/slide1.xml");
    let mut renamed = 0;
    for at in 0..bytes.len() - from.len() {
        if &bytes[at..at + from.len()] == from {
            bytes[at..at + from.len()].copy_from_slice(to);
            renamed += 1;
        }
    }
    assert_eq!(renamed, 2);
    let (blocks, truncated) = read(&bytes);
    assert_eq!((blocks[0].text.as_str(), truncated), ("last", false));
}

#[test]
fn the_deck_says_who_wrote_it() {
    let core = br#"<cp:coreProperties xmlns:cp="c" xmlns:dc="d" xmlns:dcterms="t"><dc:title>Kickoff</dc:title><dc:creator>Ayu</dc:creator><dcterms:created>2026-01-02T03:04:05Z</dcterms:created></cp:coreProperties>"#;
    let rig = Rig::new();
    let file = deck(&[(slide(""), None)], &[("docProps/core.xml", core)]);
    let (path, hash) = rig.write("a.pptx", &file);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(matches!(outcome, ExtractionOutcome::Extracted { .. }));
    let entry = std::fs::read_to_string(&rig.cache_files()[0]).expect("entry");
    let done = entry.lines().last().expect("done");
    for field in [
        r#""title":"Kickoff""#,
        r#""author":"Ayu""#,
        r#""created":"2026-01-02T03:04:05Z""#,
    ] {
        assert!(done.contains(field), "{field}: {done}");
    }
}

#[test]
fn a_file_over_the_input_cap_is_too_large() {
    let mut bytes = one("");
    bytes.resize(128 * MIB + 1, 0);
    fails(&bytes, "too_large");
}
