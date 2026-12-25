//! The supervisor and the real EPUB worker together (task #323): books built here and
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

const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

fn page(title: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml"><head><title>{title}</title><style>p {{ color: red }}</style></head><body>{body}</body></html>"#
    )
}

/// An `item` of the manifest.
fn item(id: &str, href: &str) -> String {
    format!(r#"<item id="{id}" href="{href}" media-type="application/xhtml+xml"/>"#)
}

fn package(metadata: &str, manifest: &str, spine: &[&str]) -> String {
    let spine: String = spine
        .iter()
        .map(|id| format!(r#"<itemref idref="{id}"/>"#))
        .collect();
    format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{metadata}</metadata><manifest>{manifest}</manifest><spine toc="ncx">{spine}</spine></package>"#
    )
}

/// A book of these bodies, `OEBPS/c1.xhtml` onwards, all in the spine, then `more`,
/// which replaces a part of the same name.
fn book(bodies: &[&str], more: &[(&str, &[u8])]) -> Vec<u8> {
    let mut parts = vec![("mimetype".to_owned(), "application/epub+zip".to_owned())];
    let mut manifest = String::new();
    let mut ids = Vec::new();
    for (n, body) in bodies.iter().enumerate() {
        let n = n + 1;
        manifest.push_str(&item(&format!("c{n}"), &format!("c{n}.xhtml")));
        ids.push(format!("c{n}"));
        parts.push((format!("OEBPS/c{n}.xhtml"), page("", body)));
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    parts.push(("META-INF/container.xml".to_owned(), CONTAINER.to_owned()));
    parts.push(("OEBPS/book.opf".to_owned(), package("", &manifest, &ids)));
    let mut all: Vec<(&str, &[u8])> = more.to_vec();
    all.extend(
        parts
            .iter()
            .filter(|(name, _)| !more.iter().any(|(given, _)| given == name))
            .map(|(name, data)| (name.as_str(), data.as_bytes())),
    );
    archive(&all)
}

/// The book of one chapter, with this package document.
fn with_package(opf: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
    let mut parts = vec![("OEBPS/book.opf", opf.as_bytes())];
    parts.extend_from_slice(more);
    book(&["<p>one</p>"], &parts)
}

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-epub"),
            workers.join("serat-extract-epub"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

/// The blocks of an extraction that succeeded, and whether it was truncated.
fn read(bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.epub", bytes);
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
            assert_eq!((page_count, needs_ocr), (None, false));
            (blocks.map(|b| b.expect("readable")).collect(), truncated)
        }
        other => panic!("not extracted: {other:?}"),
    }
}

fn fails(bytes: &[u8], kind: &str) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.epub", bytes);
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

/// A title page, two chapters, a non-linear note, an encrypted chapter, and the things
/// that are not read.
fn fixture() -> Vec<u8> {
    let metadata = r##"<dc:title id="t">The  Harbour
        Book</dc:title><dc:title>Second title</dc:title><dc:creator>Ayu</dc:creator><dc:creator>Budi</dc:creator><dc:date>2026-01-02</dc:date><dc:language>id</dc:language><dc:identifier>urn:uuid:1</dc:identifier><meta property="dcterms:modified">2026-03-04T05:06:07Z</meta><meta refines="#t" property="dcterms:modified">1999-01-01</meta>"##;
    let manifest = [
        item("title", "text/title.xhtml"),
        item("one", "text/chapter%201.xhtml#start"),
        item("two", "text/two.xhtml"),
        item("note", "text/note.xhtml"),
        item("locked", "text/locked.xhtml"),
        r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="scripted nav"/>"#.to_owned(),
        r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#.to_owned(),
        r#"<item id="font" href="font.otf" media-type="font/otf"/>"#.to_owned(),
    ]
    .concat();
    let opf = package(
        metadata,
        &manifest,
        &["title", "nav", "one", "two", "note", "locked"],
    )
    .replace(r#"idref="note""#, r#"idref="note" linear="no""#);
    let title = page("Title page", "<div>The Harbour Book</div><p>by Ayu</p>");
    let one = r#"<?xml version="1.0"?><!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd"><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Ignored</title></head><body>
<p>Before the heading.</p>
<section><h1>The <em>Tides</em><br/>Part&nbsp;one</h1>
  <p>High&#32;water &amp; low&mdash;water,
     twice   a day.<br/>Every day.</p>
  <ul><li>spring</li><li><p>neap</p></li></ul>
  <section><h2>Table</h2>
  <table><caption>Depths</caption><thead><tr><th>Berth</th><th>Depth</th><th></th></tr></thead>
    <tbody><tr><td><p>A</p><p>north</p></td><td>4 m</td></tr><tr><td/><td/></tr><tr><td/><td>6 m</td></tr></tbody></table></section>
  <aside epub:type="footnote"><p>A footnote.</p></aside></section>
<script>var hidden = 1;</script><style>x</style><nav><p>Contents</p></nav>
<svg xmlns="http://www.w3.org/2000/svg"><text>drawn</text></svg><math><mi>x</mi></math>
<img src="../img/a.png" alt="A boat"/>
</body></html>"#;
    let two = page(
        "Two",
        "<h2>Moorings</h2><pre>line one\nline two</pre><ol><li>bow</li></ol>",
    );
    let note = page("Aside", "<p>Off the reading order.</p>");
    let nav = page(
        "Contents",
        "<p>Start here.</p><nav><ol><li>The Tides</li></ol></nav><p>Thanks.</p>",
    );
    let encryption = r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/><enc:CipherData><enc:CipherReference URI="OEBPS/text/locked.xhtml"/></enc:CipherData></enc:EncryptedData><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/><enc:CipherData><enc:CipherReference URI="OEBPS/font.otf"/></enc:CipherData></enc:EncryptedData></encryption>"#;
    archive(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("META-INF/encryption.xml", encryption.as_bytes()),
        ("OEBPS/book.opf", opf.as_bytes()),
        ("OEBPS/nav.xhtml", nav.as_bytes()),
        ("OEBPS/toc.ncx", b"<ncx><text>The Tides</text></ncx>"),
        ("OEBPS/font.otf", b"\x00\x01\x02\xff"),
        ("OEBPS/text/title.xhtml", title.as_bytes()),
        ("OEBPS/text/chapter 1.xhtml", one.as_bytes()),
        ("OEBPS/text/two.xhtml", two.as_bytes()),
        ("OEBPS/text/note.xhtml", note.as_bytes()),
        // Ciphertext.
        ("OEBPS/text/locked.xhtml", b"\x8a\x11<\xfe\x00"),
    ])
}

#[test]
fn a_book_is_read_in_spine_order() {
    let (blocks, truncated) = read(&fixture());
    // The encrypted chapter is left out, and said to be.
    assert!(truncated);
    assert_eq!(
        shapes(&blocks),
        [
            ("para", "sec:1", "The Harbour Book\nby Ayu"),
            // The navigation document is in the spine: read, but for its `nav`.
            ("para", "sec:2", "Start here.\nThanks."),
            ("para", "sec:3", "Before the heading."),
            ("heading", "sec:3", "The Tides Part\u{a0}one"),
            (
                "para",
                "sec:3",
                "High water & low\u{2014}water, twice a day.\nEvery day.\nspring\nneap"
            ),
            ("heading", "sec:3", "Table"),
            (
                "para",
                "sec:3",
                "Depths\nBerth\tDepth\nA north\t4 m\n\t6 m\nA footnote."
            ),
            ("heading", "sec:4", "Moorings"),
            ("para", "sec:4", "line one\nline two\nbow"),
            ("para", "sec:5", "Off the reading order."),
        ]
    );
    assert_eq!(blocks[0].heading_path, ["Title page"]);
    assert_eq!(blocks[1].heading_path, ["Contents"]);
    assert!(blocks[2].heading_path.is_empty());
    assert_eq!(blocks[3].heading_level, Some(1));
    assert!(blocks[3].heading_path.is_empty());
    assert_eq!(blocks[4].heading_path, ["The Tides Part\u{a0}one"]);
    assert_eq!(blocks[5].heading_level, Some(2));
    assert_eq!(blocks[5].heading_path, ["The Tides Part\u{a0}one"]);
    assert_eq!(blocks[6].heading_path, ["The Tides Part\u{a0}one", "Table"]);
    // Each item starts anew.
    assert!(blocks[7].heading_path.is_empty());
    assert_eq!(blocks[8].heading_path, ["Moorings"]);
}

#[test]
fn the_book_says_who_wrote_it() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.epub", &fixture());
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(matches!(outcome, ExtractionOutcome::Extracted { .. }));
    let entry = std::fs::read_to_string(&rig.cache_files()[0]).expect("entry");
    let done = entry.lines().last().expect("done");
    for field in [
        r#""title":"The Harbour Book""#,
        r#""author":"Ayu; Budi""#,
        r#""created":"2026-01-02""#,
        r#""modified":"2026-03-04T05:06:07Z""#,
    ] {
        assert!(done.contains(field), "{field}: {done}");
    }
}

/// EPUB 2: no navigation document, a DOCTYPE with its identifiers, named entities.
#[test]
fn epub_2_is_read() {
    let opf = package(
        r#"<dc:title>Old</dc:title><dc:date opf:event="publication" xmlns:opf="o">2001</dc:date><meta name="cover" content="c"/>"#,
        &item("c1", "c1.xhtml"),
        &["c1"],
    )
    .replace(r#"version="3.0""#, r#"version="2.0""#);
    let (blocks, truncated) = read(&with_package(&opf, &[]));
    assert!(!truncated);
    assert_eq!(shapes(&blocks), [("para", "sec:1", "one")]);
}

#[test]
fn what_is_not_an_epub_is_unsupported() {
    fails(&archive(&[("readme.txt", b"hello")]), "unsupported");
    fails(&archive(&[]), "unsupported");
    // No container, though there is a package.
    let opf = package("", "", &[]);
    fails(
        &archive(&[("OEBPS/book.opf", opf.as_bytes())]),
        "unsupported",
    );
    // A container that names none, or names one that is not there, or is not one.
    let container = ("META-INF/container.xml", CONTAINER.as_bytes());
    fails(
        &archive(&[("META-INF/container.xml", b"<container/>")]),
        "unsupported",
    );
    fails(&archive(&[container]), "unsupported");
    fails(
        &archive(&[container, ("OEBPS/book.opf", b"<html/>")]),
        "unsupported",
    );
    fails(b"not a zip at all", "malformed");
    let whole = book(&["<p>some text</p>"], &[]);
    for length in [0, 3, 30, whole.len() / 2, whole.len() - 1] {
        fails(&whole[..length], "malformed");
    }
}

#[test]
fn an_encrypted_package_is_said_to_be() {
    let encryption = br#"<encryption><EncryptedData><CipherData><CipherReference URI="OEBPS/book.opf"/></CipherData></EncryptedData></encryption>"#;
    fails(
        &book(&["<p>a</p>"], &[("META-INF/encryption.xml", encryption)]),
        "encrypted",
    );
}

#[test]
fn an_item_that_is_not_there_keeps_its_number_and_truncates() {
    let manifest = [
        item("gone", "missing.xhtml"),
        item("out", "http://example.invalid/a.xhtml"),
        r#"<item id="pic" href="c1.xhtml" media-type="image/svg+xml"/>"#.to_owned(),
        item("c1", "c1.xhtml"),
    ]
    .concat();
    for absent in ["gone", "unlisted", "out", "pic"] {
        let opf = package("", &manifest, &[absent, "c1"]);
        let (blocks, truncated) = read(&with_package(&opf, &[]));
        assert!(truncated, "{absent}");
        assert_eq!(shapes(&blocks), [("para", "sec:2", "one")], "{absent}");
    }
}

/// Nothing in a manifest is followed but from the spine, one step.
#[test]
fn a_manifest_that_names_itself_ends() {
    let manifest = [
        r#"<item id="a" href="book.opf" media-type="application/xhtml+xml" fallback="a"/>"#,
        r#"<item id="b" href="c1.xhtml" media-type="x/y" fallback="c"/>"#,
        r#"<item id="c" href="c1.xhtml" media-type="x/y" fallback="b"/>"#,
        &item("c1", "c1.xhtml"),
    ]
    .concat();
    let opf = package("", &manifest, &["a", "b", "c1", "c1"]);
    let (blocks, truncated) = read(&with_package(&opf, &[]));
    assert!(truncated);
    assert_eq!(
        shapes(&blocks),
        [("para", "sec:3", "one"), ("para", "sec:4", "one")]
    );
}

/// An item may be anywhere in the archive. A reference that climbs above its root
/// finds only what the archive has there.
#[test]
fn a_path_out_of_the_package_directory_stays_in_the_archive() {
    let beside = page("", "<p>beside</p>");
    for href in [
        "../x.xhtml",
        "../../../../x.xhtml",
        "/x.xhtml",
        "%2E%2E/x.xhtml",
    ] {
        let opf = package("", &item("x", href), &["x"]);
        let (blocks, truncated) = read(&with_package(&opf, &[("x.xhtml", beside.as_bytes())]));
        assert_eq!(
            (blocks[0].text.as_str(), truncated),
            ("beside", false),
            "{href}"
        );
    }
    let opf = package("", &item("x", "../../etc/passwd"), &["x"]);
    let (blocks, truncated) = read(&with_package(&opf, &[]));
    assert!(truncated && blocks.is_empty());
}

#[test]
fn ten_thousand_items_are_read_and_no_more() {
    for (count, cut) in [(10_000, false), (10_001, true)] {
        let opf = package("", &item("c1", "c1.xhtml"), &vec!["c1"; count]);
        let (blocks, truncated) = read(&with_package(&opf, &[]));
        assert_eq!((blocks.len(), truncated), (10_000, cut));
        assert_eq!(blocks[9_999].locator, "sec:10000");
    }
}

#[test]
fn a_long_item_is_cut_at_its_cap() {
    let long = format!("<p>{}</p><p>lost</p>", "word ".repeat(MIB));
    let (blocks, truncated) = read(&book(&[&long, "<p>next</p>"], &[]));
    assert!(truncated);
    assert!(blocks.iter().all(|b| b.text.len() <= MAX_BLOCK_TEXT_BYTES));
    let first: usize = blocks
        .iter()
        .filter(|b| b.locator == "sec:1")
        .map(|b| b.text.len())
        .sum();
    assert!((4 * MIB - 1024..=4 * MIB).contains(&first), "{first}");
    assert_eq!(blocks.last().expect("blocks").text, "next");
}

/// Parts that inflate far past their cap are read as far as it and no further.
#[test]
fn bombs_stop_at_the_caps() {
    let padding = "a".repeat(70 * MIB);
    let bomb = format!("<p>kept</p><!--{padding}--><p>lost</p>");
    let file = book(&[&bomb], &[]);
    assert!(file.len() < MIB);
    let (blocks, truncated) = read(&file);
    assert!(truncated);
    assert_eq!(shapes(&blocks), [("para", "sec:1", "kept")]);

    // One item under very many names shares one budget of 256 MiB.
    let padded = page("", &format!("<p>x</p><!--{}-->", "a".repeat(3 * MIB)));
    let opf = package("", &item("c1", "c1.xhtml"), &vec!["c1"; 2000]);
    let (blocks, truncated) = read(&with_package(
        &opf,
        &[("OEBPS/c1.xhtml", padded.as_bytes())],
    ));
    assert!(truncated);
    assert!((85..=86).contains(&blocks.len()), "{}", blocks.len());

    // The package and the list of what is encrypted stop at 4 MiB.
    let long = package("", &item("c1", "c1.xhtml"), &["c1"])
        .replace("</package>", &format!("<!--{padding}--></package>"));
    let (blocks, truncated) = read(&with_package(&long, &[]));
    assert!(truncated);
    assert_eq!(blocks[0].text, "one");
    let listed = format!("<encryption><!--{padding}--></encryption>");
    let (_, truncated) = read(&book(
        &["<p>a</p>"],
        &[("META-INF/encryption.xml", listed.as_bytes())],
    ));
    assert!(truncated);
}

#[test]
fn a_declared_or_unknown_entity_is_malformed() {
    for doctype in [
        r#"<!DOCTYPE html [<!ENTITY x SYSTEM "file:///etc/passwd">]>"#,
        r#"<!DOCTYPE html [<!ENTITY a "aaaaaaaaaa"><!ENTITY x "&a;&a;&a;&a;&a;&a;&a;&a;">]>"#,
        "<!DOCTYPE html []>",
        // Passed over and never fetched, so the entity is unknown.
        r#"<!DOCTYPE html SYSTEM "http://example.invalid/a.dtd">"#,
    ] {
        let hostile = format!("{doctype}<html><body><p>&x;</p></body></html>");
        fails(
            &book(&[""], &[("OEBPS/c1.xhtml", hostile.as_bytes())]),
            "malformed",
        );
    }
    // The package documents have no document type at all.
    let opf = format!(
        r#"<!DOCTYPE package SYSTEM "a.dtd">{}"#,
        package("", "", &[]).replace(r#"<?xml version="1.0"?>"#, "")
    );
    fails(&with_package(&opf, &[]), "malformed");
    fails(
        &with_package(&package("<dc:title>&nbsp;</dc:title>", "", &[]), &[]),
        "malformed",
    );
}

#[test]
fn a_binary_or_broken_item_is_malformed() {
    for data in [
        &b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\xff\xfe"[..],
        b"<html><body><p></body></html>",
    ] {
        fails(&book(&[""], &[("OEBPS/c1.xhtml", data)]), "malformed");
    }
    // What came before the damage is kept.
    let (blocks, truncated) = read(&book(
        &[""],
        &[("OEBPS/c1.xhtml", b"<html><body>cut short")],
    ));
    assert_eq!((blocks[0].text.as_str(), truncated), ("cut short", true));
    // Text that is no web page.
    let (blocks, truncated) = read(&book(&[""], &[("OEBPS/c1.xhtml", b"plain words")]));
    assert!(truncated && blocks.is_empty());
}

#[test]
fn elements_nested_too_deeply_are_malformed() {
    let nested = |depth: usize| {
        let body = format!("{}deep{}", "<div>".repeat(depth), "</div>".repeat(depth));
        book(&[&body], &[])
    };
    let (blocks, truncated) = read(&nested(250));
    assert_eq!((blocks[0].text.as_str(), truncated), ("deep", false));
    fails(&nested(255), "malformed");
    fails(&nested(100_000), "malformed");
}

#[test]
fn of_two_entries_with_one_name_the_last_wins() {
    // The extra parts are written first, so `c0` comes before the book's own chapter.
    let first = page("", "<p>first</p>");
    let mut bytes = book(
        &["<p>last</p>"],
        &[
            ("OEBPS/c0.xhtml", first.as_bytes()),
            ("/OEBPS/c1.xhtml", b"absolute"),
            ("../OEBPS/c1.xhtml", b"parent"),
        ],
    );
    // The writer refuses a second entry of one name, so it is renamed afterwards, in
    // its own header and in the central directory.
    let (from, to) = (b"OEBPS/c0.xhtml", b"OEBPS/c1.xhtml");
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
fn a_file_over_the_input_cap_is_too_large() {
    let mut bytes = book(&[""], &[]);
    bytes.resize(128 * MIB + 1, 0);
    fails(&bytes, "too_large");
}

/// Where the data of the entry `name` starts, from its local header.
fn data_of(bytes: &[u8], name: &str) -> usize {
    let at = bytes
        .windows(name.len())
        .position(|w| w == name.as_bytes())
        .expect("the entry");
    let header = at - 30;
    assert_eq!(&bytes[header..header + 4], b"PK\x03\x04");
    let extra = u16::from_le_bytes([bytes[header + 28], bytes[header + 29]]);
    at + name.len() + usize::from(extra)
}

/// A damaged item costs that item and not the book (ADR-0024 Amendment 7 ruling 6).
#[test]
fn a_damaged_item_stops_and_the_book_goes_on() {
    let around = |item: &[u8]| {
        book(
            &["<p>one</p>", "", "<p>three</p>"],
            &[("OEBPS/c2.xhtml", item)],
        )
    };
    let deep = format!("<html><body><p>before</p>{}lost", "<div>".repeat(300));
    let utf16: Vec<u8> = "\u{feff}<html><body><p>lost</p></body></html>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for (damaged, kept) in [
        (
            &b"<html><body><p>before</p><p></b></body></html>"[..],
            Some("before"),
        ),
        (
            b"<html><body><p>before</p><p>a &nope; b</p></body></html>",
            Some("before\na"),
        ),
        (
            br#"<!DOCTYPE html [<!ENTITY x SYSTEM "file:///etc/passwd">]><html><body><p>lost</p></body></html>"#,
            None,
        ),
        (deep.as_bytes(), Some("before")),
        (b"<html><body><p>before</p>\xff\xfe\x00</body></html>", Some("before")),
        (&utf16, None),
    ] {
        let (blocks, truncated) = read(&around(damaged));
        let mut expected = vec![("para", "sec:1", "one")];
        expected.extend(kept.map(|text| ("para", "sec:2", text)));
        expected.push(("para", "sec:3", "three"));
        assert_eq!(shapes(&blocks), expected, "{damaged:?}");
        assert!(truncated);
    }

    // An entry that does not inflate: a block type that deflate does not have.
    let mut bytes = around(b"<html/>");
    let data = data_of(&bytes, "OEBPS/c2.xhtml");
    bytes[data] = 0x07;
    let (blocks, truncated) = read(&bytes);
    assert_eq!(
        shapes(&blocks),
        [("para", "sec:1", "one"), ("para", "sec:3", "three")]
    );
    assert!(truncated);
}

/// An item that fails has spent what it inflated, so naming it again is not free.
#[test]
fn a_broken_item_named_many_times_stops_at_the_budget() {
    let broken = format!("<html><body><p>x</p><!--{}--></b>", "a".repeat(3 * MIB));
    let opf = package("", &item("c1", "c1.xhtml"), &vec!["c1"; 2000]);
    let (blocks, truncated) = read(&with_package(
        &opf,
        &[("OEBPS/c1.xhtml", broken.as_bytes())],
    ));
    assert!(truncated);
    assert!((85..=86).contains(&blocks.len()), "{}", blocks.len());
}

/// No block, and items are the reason: the book is not shown as read and empty.
#[test]
fn a_book_with_nothing_to_give_says_why() {
    let listing = |parts: &[&str]| {
        let entries: String = parts
            .iter()
            .map(|p| format!(r#"<CipherReference URI="{p}"/>"#))
            .collect();
        format!("<encryption>{entries}</encryption>")
    };
    let all = listing(&["OEBPS/c1.xhtml", "OEBPS/c2.xhtml"]);
    fails(
        &book(
            &["<p>a</p>", "<p>b</p>"],
            &[("META-INF/encryption.xml", all.as_bytes())],
        ),
        "encrypted",
    );
    // Encryption outranks an earlier damaged item.
    let second = listing(&["OEBPS/c2.xhtml"]);
    fails(
        &book(
            &["", "<p>b</p>"],
            &[
                ("OEBPS/c1.xhtml", b"<html></b>"),
                ("META-INF/encryption.xml", second.as_bytes()),
            ],
        ),
        "encrypted",
    );
    // Otherwise the first damaged item names it.
    let utf16 = b"\xff\xfe<\x00";
    let parts: [(&str, &[u8]); 2] = [("OEBPS/c1.xhtml", utf16), ("OEBPS/c2.xhtml", b"<html></b>")];
    fails(&book(&["", ""], &parts), "unsupported");

    // Pictures only is neither.
    let pictures = r#"<item id="p" href="p.jpg" media-type="image/jpeg"/>"#;
    let (blocks, truncated) = read(&with_package(&package("", pictures, &["p"]), &[]));
    assert!(truncated && blocks.is_empty());
}

#[test]
fn named_entities_soft_hyphens_and_ruby_leave_words_whole() {
    let body = "<p>c&oelig;ur &alpha;&omega; &Scaron;koda hy&shy;phen so\u{ad}ft <ruby>\u{6f22}<rp>(</rp><rt>kan</rt><rp>)</rp>\u{5b57}<rt>ji</rt></ruby></p><center>One</center><hgroup>Two</hgroup><fieldset><legend>Three</legend>Four</fieldset>";
    let (blocks, truncated) = read(&book(&[body], &[]));
    assert!(!truncated);
    assert_eq!(
        blocks[0].text,
        "c\u{153}ur \u{3b1}\u{3c9} \u{160}koda hyphen soft \u{6f22}\u{5b57}\nOne\nTwo\nThree\nFour"
    );
}

/// An item's reference is resolved once, and a very long one names nothing.
#[test]
fn a_long_reference_named_many_times_is_cheap() {
    let manifest = [
        item("long", &"a/".repeat(3 * MIB / 2)),
        item("c1", "c1.xhtml"),
    ]
    .concat();
    let mut spine = vec!["long"; 9_999];
    spine.push("c1");
    let (blocks, truncated) = read(&with_package(&package("", &manifest, &spine), &[]));
    assert!(truncated);
    assert_eq!(shapes(&blocks), [("para", "sec:10000", "one")]);
}

#[test]
fn a_cut_container_is_said_to_be() {
    let padded = CONTAINER.replace(
        "</container>",
        &format!("<!--{}--></container>", "a".repeat(5 * MIB)),
    );
    let (blocks, truncated) = read(&book(
        &["<p>one</p>"],
        &[("META-INF/container.xml", padded.as_bytes())],
    ));
    assert!(truncated);
    assert_eq!(blocks[0].text, "one");
}

/// Very many items under a long package directory cost what they say, not the
/// directory each.
#[test]
fn very_many_items_under_a_long_directory_stay_bounded() {
    let directory = "d/".repeat(2000);
    let manifest: String = (0..125_000)
        .map(|n| format!(r#"<item id="{n}" href="x"/>"#))
        .chain([item("c1", "c1.xhtml")])
        .collect();
    let opf = package("", &manifest, &["c1"]);
    assert!(opf.len() < 4 * MIB, "{}", opf.len());
    let container = CONTAINER.replace("OEBPS/", &directory);
    let (opf_name, chapter_name) = (
        format!("{directory}book.opf"),
        format!("{directory}c1.xhtml"),
    );
    let chapter = page("", "<p>one</p>");
    let (blocks, truncated) = read(&archive(&[
        ("META-INF/container.xml", container.as_bytes()),
        (&opf_name, opf.as_bytes()),
        (&chapter_name, chapter.as_bytes()),
    ]));
    assert!(!truncated);
    assert_eq!(shapes(&blocks), [("para", "sec:1", "one")]);
}
