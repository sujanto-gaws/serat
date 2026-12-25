//! The supervisor and the real DOCX worker together (task #307): packages built here
//! and the hostile ones through a confined child. FR-BIN-05, FR-BIN-06, FR-BIN-07,
//! NFR-REL-03, NFR-SEC-03.
#![cfg(target_os = "linux")]

mod support;

use std::io::{Cursor, Write};
use std::sync::Arc;
use std::time::Instant;

use serat_core::{AssetExtractor, ExtractedBlock, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::{Limits, MAX_BLOCK_TEXT_BYTES};
use support::{Rig, Root, texts, worker_binary};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;

fn archive(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, data) in parts {
        zip.start_file(*name, options).expect("entry");
        zip.write_all(data).expect("data");
    }
    zip.finish().expect("zip").into_inner()
}

fn document(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{body}</w:body></w:document>"#
    )
}

fn docx(body: &str) -> Vec<u8> {
    archive(&[("word/document.xml", document(body).as_bytes())])
}

fn p(text: &str) -> String {
    format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
}

fn styled(style: &str, text: &str) -> String {
    format!("<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn table(rows: &[&[&str]]) -> String {
    let rows: String = rows
        .iter()
        .map(|row| {
            let cells: String = row
                .iter()
                .map(|cell| format!("<w:tc>{}</w:tc>", p(cell)))
                .collect();
            format!("<w:tr>{cells}</w:tr>")
        })
        .collect();
    format!("<w:tbl>{rows}</w:tbl>")
}

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-docx"),
            workers.join("serat-extract-docx"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

/// The blocks of an extraction that succeeded, and whether it was truncated.
fn extracted(bytes: &[u8], limits: Limits) -> (Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.docx", bytes);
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

fn read(bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    extracted(bytes, Limits::default())
}

fn fails(bytes: &[u8], kind: &str) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.docx", bytes);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == kind),
        "{kind}: {outcome:?}"
    );
}

/// `(kind, locator, heading path, text)` of each block.
fn shape(blocks: &[ExtractedBlock]) -> Vec<(&str, &str, String, &str)> {
    blocks
        .iter()
        .map(|b| {
            (
                b.kind,
                b.locator.as_str(),
                b.heading_path.join("/"),
                b.text.as_str(),
            )
        })
        .collect()
}

#[test]
fn headings_paragraphs_and_tables_are_blocks_in_their_sections() {
    let styles = format!(
        r#"<w:styles {NS}><w:style w:type="paragraph" w:styleId="Judul"><w:name w:val="heading 1"/></w:style><w:style w:type="paragraph" w:styleId="Sub"><w:basedOn w:val="Judul"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style></w:styles>"#
    );
    let body = [
        p("Before."),
        styled("Judul", "One"),
        p("a &amp; b &#x263A; <![CDATA[<c>]]>"),
        "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\"/></w:tabs></w:pPr><w:r><w:t>x</w:t><w:tab/><w:t>y</w:t><w:br/><w:t>z</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:r><w:instrText>PAGE</w:instrText><w:drawing/></w:r></w:p>".to_owned(),
        styled("Sub", "Two"),
        table(&[&["name", "qty"], &["apple", "3"], &["", ""]]),
        format!(
            "<w:p><w:r><mc:AlternateContent><mc:Choice><w:txbxContent>{}</w:txbxContent></mc:Choice><mc:Fallback><w:txbxContent>{}</w:txbxContent></mc:Fallback></mc:AlternateContent></w:r><w:r><w:t>around</w:t></w:r></w:p>",
            styled("Judul", "boxed"),
            p("boxed")
        ),
        // A heading with no text is counted and makes no block.
        styled("Judul", ""),
        "<w:sdt><w:sdtContent>".to_owned()
            + &p("inside a control")
            + &styled("Judul", "In a control")
            + "</w:sdtContent></w:sdt>",
        // A level past 6, on a style the package does not define.
        styled("Heading9", "Undefined style"),
    ]
    .concat();
    let file = archive(&[
        ("word/document.xml", document(&body).as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/media/image1.png", b"\x89PNG not read"),
    ]);
    let (blocks, truncated) = read(&file);
    let s = String::from;
    assert_eq!(
        shape(&blocks),
        [
            ("para", "sec:0", s(""), "Before."),
            ("heading", "sec:1", s(""), "One"),
            ("para", "sec:1", s("One"), "a & b \u{263a} <c>\nx\ty\nz"),
            ("heading", "sec:2", s("One"), "Two"),
            ("table", "sec:2", s("One/Two"), "name\tqty\napple\t3"),
            ("para", "sec:2", s("One/Two"), "boxed\naround"),
            ("para", "sec:3", s(""), "inside a control"),
            ("heading", "sec:4", s(""), "In a control"),
            ("heading", "sec:5", s("In a control"), "Undefined style"),
        ]
    );
    assert_eq!(blocks[1].heading_level, Some(1));
    assert_eq!(blocks[3].heading_level, Some(2));
    assert_eq!(blocks[8].heading_level, Some(6));
    assert!(!truncated);
}

#[test]
fn paragraphs_and_rows_come_in_windows_of_fifty() {
    let paragraphs: String = (1..=120).map(|n| p(&format!("p{n}"))).collect();
    let rows: Vec<Vec<&str>> = vec![vec!["a", "b"]; 70];
    let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
    let long = "word ".repeat(40_000);
    let (blocks, truncated) = read(&docx(&(paragraphs + &table(&rows) + &p(&long))));
    assert!(!truncated);
    let lines: Vec<(&str, usize)> = blocks
        .iter()
        .map(|b| (b.kind, b.text.lines().count()))
        .collect();
    assert_eq!(
        lines[..5],
        [
            ("para", 50),
            ("para", 50),
            ("para", 20),
            ("table", 50),
            ("table", 20)
        ]
    );
    assert!(blocks.iter().all(|b| b.text.len() <= MAX_BLOCK_TEXT_BYTES));
    let words: usize = blocks[5..]
        .iter()
        .map(|b| b.text.matches("word").count())
        .sum();
    assert_eq!(words, 40_000);
}

/// The main part is found by its relationship, and the core properties are sent in
/// `Done::meta`.
#[test]
fn the_package_names_its_document_and_says_who_wrote_it() {
    let rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="/word/document2.xml"/></Relationships>"#;
    let core = br#"<cp:coreProperties xmlns:cp="c" xmlns:dc="d" xmlns:dcterms="t"><dc:title>  A
 title </dc:title><dc:creator>Ayu &amp; Budi</dc:creator><dcterms:created>2026-01-02T03:04:05Z</dcterms:created><dcterms:modified>2026-02-03T04:05:06</dcterms:modified></cp:coreProperties>"#;
    let body = document(&p("text"));
    let file = archive(&[
        ("_rels/.rels", rels),
        ("docProps/core.xml", core),
        ("word/document2.xml", body.as_bytes()),
    ]);
    let rig = Rig::new();
    let (path, hash) = rig.write("a.docx", &file);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert_eq!(texts(outcome), ["text"]);
    let entry = std::fs::read_to_string(&rig.cache_files()[0]).expect("entry");
    let done = entry.lines().last().expect("done");
    for field in [
        r#""title":"A title""#,
        r#""author":"Ayu & Budi""#,
        r#""created":"2026-01-02T03:04:05Z""#,
        r#""modified":"2026-02-03""#,
    ] {
        assert!(done.contains(field), "{field}: {done}");
    }

    // A broken one is left out and the text is still given.
    let file = archive(&[
        ("docProps/core.xml", b"<!DOCTYPE x><x/>"),
        ("word/document.xml", body.as_bytes()),
    ]);
    assert_eq!(read(&file).0.len(), 1);
}

#[test]
fn a_document_type_or_an_external_entity_is_malformed() {
    for doctype in [
        r#"<!DOCTYPE w:document [<!ENTITY x SYSTEM "file:///etc/passwd">]>"#,
        r#"<!DOCTYPE w:document SYSTEM "http://example.invalid/a.dtd">"#,
        r#"<!DOCTYPE w:document [<!ENTITY a "aaaaaaaaaa"><!ENTITY x "&a;&a;&a;&a;&a;&a;&a;&a;">]>"#,
        "",
    ] {
        let xml = format!(
            "<?xml version=\"1.0\"?>{doctype}<w:document {NS}><w:body>{}</w:body></w:document>",
            p("&x;")
        );
        fails(
            &archive(&[("word/document.xml", xml.as_bytes())]),
            "malformed",
        );
    }
    // In the styles too.
    let file = archive(&[
        ("word/document.xml", document(&p("a")).as_bytes()),
        ("word/styles.xml", b"<!DOCTYPE x><x/>"),
    ]);
    fails(&file, "malformed");
}

#[test]
fn a_broken_package_is_said_to_be() {
    let whole = docx(&p("some text"));
    for length in [0, 3, 30, whole.len() / 2, whole.len() - 1] {
        fails(&whole[..length], "malformed");
    }
    fails(b"not a zip at all", "malformed");
    // A part that stops with its elements open, and one that is not XML.
    let cut = &document(&p("a"))[..200];
    fails(
        &archive(&[("word/document.xml", cut.as_bytes())]),
        "malformed",
    );
    fails(
        &archive(&[("word/document.xml", b"<w:body></w:p>")]),
        "malformed",
    );
    let deep = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
    fails(&docx(&deep), "malformed");
    // A stored byte changed under its checksum.
    let mut stored = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    stored
        .start_file("word/document.xml", options)
        .expect("entry");
    stored
        .write_all(document(&p("needle")).as_bytes())
        .expect("data");
    let mut bytes = stored.finish().expect("zip").into_inner();
    let at = bytes
        .windows(6)
        .position(|w| w == b"needle")
        .expect("there");
    bytes[at] = b'N';
    fails(&bytes, "malformed");
}

#[test]
fn what_is_not_a_word_document_is_unsupported_or_encrypted() {
    fails(&archive(&[("readme.txt", b"hello")]), "unsupported");
    fails(&archive(&[]), "unsupported");
    fails(
        &archive(&[("word/document.xml", b"<workbook><sheets/></workbook>")]),
        "unsupported",
    );
    // An archive inside an archive is not entered.
    let inner = docx(&p("inner"));
    fails(&archive(&[("inner.docx", &inner)]), "unsupported");
    let mut ole = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
    ole.resize(4096, 0);
    fails(&ole, "encrypted");
}

/// Some 100 KB that inflate to 100 MiB: read as far as the cap and no further, in one
/// piece of XML or in very many.
#[test]
fn a_zip_bomb_stops_at_the_part_cap() {
    let flat = "a".repeat(100 * 1024 * 1024);
    let file = docx(&(p("first") + &p(&flat)));
    assert!(file.len() < 1024 * 1024);
    let started = Instant::now();
    let (blocks, truncated) = read(&file);
    assert!(truncated && blocks[0].text == "first", "{}", blocks.len());

    let many = p("abcdefgh").repeat(1_600_000);
    let file = docx(&many);
    assert!(file.len() < 1024 * 1024);
    let (blocks, truncated) = read(&file);
    assert!(truncated && !blocks.is_empty());

    let little = Limits {
        max_text_bytes: 4000,
        ..Limits::default()
    };
    let (blocks, truncated) = extracted(&file, little);
    assert!(truncated && blocks.iter().map(|b| b.text.len()).sum::<usize>() <= 4000);
    // One table row that never ends.
    let cells = format!("<w:tc>{}</w:tc>", p(&"b".repeat(1000))).repeat(10_000);
    let (_, truncated) = extracted(
        &docx(&format!("<w:tbl><w:tr>{cells}</w:tr></w:tbl>")),
        little,
    );
    assert!(truncated);
    println!("bombs: {:?}", started.elapsed());
}

/// Styles that cannot all be had leave the text, and the result says that a heading
/// may be missing from it.
#[test]
fn styles_that_cannot_be_had_truncate() {
    let body = document(&(styled("Judul", "One") + &p("text")));
    let judul = r#"<w:style w:styleId="Judul"><w:name w:val="heading 1"/></w:style>"#;
    let styles = |before: &str| format!("<w:styles {NS}>{before}{judul}</w:styles>").into_bytes();
    let with = |part: &[u8]| {
        read(&archive(&[
            ("word/document.xml", body.as_bytes()),
            ("word/styles.xml", part),
        ]))
    };
    let (blocks, truncated) = with(&styles(""));
    assert_eq!((blocks[0].kind, truncated), ("heading", false));

    let long = format!("<!--{}-->", "a".repeat(5 * 1024 * 1024));
    let many: String = (0..16 * 1024)
        .map(|n| format!("<w:style w:styleId=\"s{n}\"/>"))
        .collect();
    let utf16: Vec<u8> = std::iter::once(0xfeff)
        .chain(String::from_utf8(styles("")).expect("text").encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    for part in [
        styles(&long),
        styles(&many),
        utf16,
        b"<w:styles></w:p>".to_vec(),
    ] {
        let (blocks, truncated) = with(&part);
        assert_eq!(
            shape(&blocks),
            [("para", "sec:0", String::new(), "One\ntext")]
        );
        assert!(truncated);
    }
}

/// The relationships past their cap may hide the main part's name; the core properties
/// past theirs cost only the metadata.
#[test]
fn a_cut_in_the_relationships_truncates_and_one_in_the_core_properties_does_not() {
    let body = document(&p("text"));
    let long = "a".repeat(5 * 1024 * 1024);
    let rels = format!("<Relationships><!--{long}--></Relationships>");
    let (blocks, truncated) = read(&archive(&[
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", body.as_bytes()),
    ]));
    assert_eq!((blocks.len(), truncated), (1, true));

    let core = format!("<coreProperties><!--{long}--><title>t</title></coreProperties>");
    let (blocks, truncated) = read(&archive(&[
        ("docProps/core.xml", core.as_bytes()),
        ("word/document.xml", body.as_bytes()),
    ]));
    assert_eq!((blocks.len(), truncated), (1, false));
}

/// Entry names are looked up and never made into paths (ADR-0024 Amendment 4 §5): of
/// two with one name the last in the central directory is read, and an absolute one or
/// one with `..` is a name nothing asks for.
#[test]
fn of_two_entries_with_one_name_the_last_wins() {
    let (first, last) = (document(&p("first")), document(&p("last")));
    let mut bytes = archive(&[
        ("word/document.xml", first.as_bytes()),
        ("word/documenu.xml", last.as_bytes()),
        ("/word/document.xml", b"absolute"),
        ("../word/document.xml", b"parent"),
    ]);
    // The writer refuses a second entry of one name, so it is renamed afterwards, in
    // its own header and in the central directory.
    let mut renamed = 0;
    for at in 0..bytes.len() - 17 {
        if &bytes[at..at + 17] == b"word/documenu.xml" {
            bytes[at..at + 17].copy_from_slice(b"word/document.xml");
            renamed += 1;
        }
    }
    assert_eq!(renamed, 2);
    let (blocks, truncated) = read(&bytes);
    assert_eq!((blocks[0].text.as_str(), truncated), ("last", false));
}

#[test]
fn a_utf_16_document_is_unsupported() {
    let xml: Vec<u8> = std::iter::once(0xfeff)
        .chain(document(&p("a")).encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    fails(&archive(&[("word/document.xml", &xml)]), "unsupported");
}

#[test]
fn tabs_after_a_text_box_and_positioned_tabs_separate_words() {
    let body = format!(
        "<w:p><w:r><w:txbxContent>{}</w:txbxContent><w:tab/><w:t>a</w:t><w:ptab/><w:t>b</w:t></w:r><w:r><w:t>c</w:t></w:r></w:p><w:p><w:r><w:t>d</w:t><w:ptab/><w:t>e</w:t></w:r></w:p>",
        p("box")
    );
    assert_eq!(read(&docx(&body)).0[0].text, "box\na\tbc\nd\te");
}

#[test]
fn a_target_may_be_written_from_the_root() {
    let body = document(&p("found"));
    for target in ["./word/other.xml", "/word/other.xml", "word/other.xml"] {
        let rels = format!(
            r#"<Relationships><Relationship Type="x/officeDocument" Target="{target}"/></Relationships>"#
        );
        let file = archive(&[
            ("_rels/.rels", rels.as_bytes()),
            ("word/other.xml", body.as_bytes()),
        ]);
        assert_eq!(read(&file).0[0].text, "found", "{target}");
    }
}

#[test]
fn a_file_over_the_input_cap_is_too_large() {
    let mut bytes = docx(&p("a"));
    bytes.resize(128 * 1024 * 1024 + 1, 0);
    fails(&bytes, "too_large");
}

/// NFR-PRF-09's input for this parser, below the queue: spawn to cache entry.
/// `cargo test --release -p serat-extract --test docx -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn ten_megabyte_extraction_time() {
    let body = p(&"a description of a purchase, paid. ".repeat(6)).repeat(40_000);
    let mut stored = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    stored
        .start_file("word/document.xml", options)
        .expect("entry");
    stored.write_all(document(&body).as_bytes()).expect("data");
    let file = stored.finish().expect("zip").into_inner();
    let mut cold: Vec<f64> = (0..20)
        .map(|_| {
            let start = Instant::now();
            assert_eq!(read(&file).0.len(), 800);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    cold.sort_by(f64::total_cmp);
    println!(
        "{} bytes: p50 {:.0} ms, p95 {:.0} ms",
        file.len(),
        cold[10],
        cold[19]
    );
}
