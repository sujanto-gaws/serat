//! The supervisor and the real XLSX worker together (task #314): packages built here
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
use support::{Rig, Root, worker_binary};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const NS: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const TYPES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn archive(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, data) in parts {
        zip.start_file(*name, options).expect("entry");
        zip.write_all(data).expect("data");
    }
    zip.finish().expect("zip").into_inner()
}

/// A workbook of these sheets (name, content of `sheetData`), with these shared
/// strings (content of `sst`) and these further parts.
fn workbook(sheets: &[(&str, &str)], strings: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
    let mut listed = String::new();
    let mut rels = format!(
        r#"<Relationship Id="s" Type="{TYPES}/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="t" Type="{TYPES}/styles" Target="/xl/styles.xml"/>"#
    );
    let mut parts = Vec::new();
    for (n, (name, data)) in sheets.iter().enumerate() {
        listed.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{n}" r:id="r{n}"/>"#
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="r{n}" Type="{TYPES}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
        parts.push((
            format!("xl/worksheets/sheet{n}.xml"),
            format!("<worksheet {NS}><sheetData>{data}</sheetData></worksheet>"),
        ));
    }
    parts.push((
        "xl/workbook.xml".to_owned(),
        format!("<workbook {NS}><sheets>{listed}</sheets></workbook>"),
    ));
    parts.push((
        "xl/_rels/workbook.xml.rels".to_owned(),
        format!("<Relationships>{rels}</Relationships>"),
    ));
    parts.push((
        "xl/sharedStrings.xml".to_owned(),
        format!("<sst {NS}>{strings}</sst>"),
    ));
    parts.push(("xl/styles.xml".to_owned(), format!("<styleSheet {NS}/>")));
    let mut all: Vec<(&str, &[u8])> = more.to_vec();
    all.extend(
        parts
            .iter()
            .filter(|(name, _)| !more.iter().any(|(given, _)| given == name))
            .map(|(name, data)| (name.as_str(), data.as_bytes())),
    );
    archive(&all)
}

fn sheet(data: &str) -> Vec<u8> {
    workbook(&[("Sheet1", data)], "", &[])
}

/// A row of cells written from column A, each an inline string.
fn row(number: u32, cells: &[&str]) -> String {
    let cells: String = cells
        .iter()
        .map(|text| format!("<c t=\"inlineStr\"><is><t>{text}</t></is></c>"))
        .collect();
    format!("<row r=\"{number}\">{cells}</row>")
}

fn extractor(rig: &Rig, limits: Limits) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-xlsx"),
            workers.join("serat-extract-xlsx"),
        )
        .expect("link");
    }
    Extractor::new(workers, rig.serat(), Arc::new(Root(rig.vault())), limits).expect("extractor")
}

/// The sheet count and blocks of an extraction that succeeded, and whether it was
/// truncated.
fn extracted(bytes: &[u8], limits: Limits) -> (u32, Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.xlsx", bytes);
    match extractor(&rig, limits).extract(&path, hash) {
        ExtractionOutcome::Extracted {
            page_count,
            needs_ocr,
            truncated,
            blocks,
            ..
        } => {
            assert!(!needs_ocr);
            (
                page_count.expect("a sheet count"),
                blocks.map(|b| b.expect("readable")).collect(),
                truncated,
            )
        }
        other => panic!("not extracted: {other:?}"),
    }
}

/// The limits with a clock that a debug worker on a busy machine stays inside: what
/// is checked here is the caps.
fn patient() -> Limits {
    Limits {
        wall_clock_ms: 600_000,
        ..Limits::default()
    }
}

fn read(bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    let (_, blocks, truncated) = extracted(bytes, patient());
    (blocks, truncated)
}

fn fails(bytes: &[u8], kind: &str) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.xlsx", bytes);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(
        matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == kind),
        "{kind}: {outcome:?}"
    );
}

/// `(locator, text)` of each block.
fn shape(blocks: &[ExtractedBlock]) -> Vec<(&str, &str)> {
    blocks
        .iter()
        .map(|b| {
            assert_eq!(b.kind, "table");
            (b.locator.as_str(), b.text.as_str())
        })
        .collect()
}

/// Names made equal by the cut, by the cleaning and by the file itself, through the
/// real worker (ADR-0024 Amendment 5, ruling 6; task #383).
#[test]
fn every_sheet_has_its_own_name_in_the_locators() {
    let one = row(1, &["x"]);
    let long = "S".repeat(600);
    let (first, second) = (format!("{long}-one"), format!("{long}-two"));
    let names = [
        &*first, &*second, "a b", "a&#10;b", "Data", "Data", "Data~2",
    ];
    let sheets: Vec<(&str, &str)> = names.iter().map(|name| (*name, one.as_str())).collect();
    let (blocks, truncated) = read(&workbook(&sheets, "", &[]));
    let located: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    let cut = "S".repeat(255);
    let shortened = "S".repeat(253);
    assert_eq!(
        located,
        [
            format!("{cut}!A1:A1"),
            format!("{shortened}~2!A1:A1"),
            "a b!A1:A1".to_owned(),
            "a b~2!A1:A1".to_owned(),
            "Data!A1:A1".to_owned(),
            "Data~3!A1:A1".to_owned(),
            "Data~2!A1:A1".to_owned(),
        ]
    );
    // The long names were cut, which loses text; a repeat alone does not.
    assert!(truncated);
    let (_, truncated) = read(&workbook(&sheets[4..6], "", &[]));
    assert!(!truncated);
}

#[test]
fn cells_are_what_the_file_stores() {
    let strings = "<si><t>name</t></si><si><r><t>ri</t></r><r><t>ch &amp; co</t></r><rPh><t>sound</t></rPh></si><si><t>two_x000D_&#10;lines</t></si>";
    let data = concat!(
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="inlineStr"><is><r><t>in</t></r><r><t>line</t></r></is></c></row>"#,
        r#"<row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>0.1000</v></c><c r="C2" t="b"><v>1</v></c><c r="D2" t="e"><v>#DIV/0!</v></c></row>"#,
        r#"<row r="3"><c r="A3" t="str"><f>CONCAT("se","cret")</f><v>cached</v></c><c r="B3"><f>1+1</f></c><c r="C3" t="s"><v>2</v></c></row>"#,
        r#"<row r="5"><c r="B5" t="d"><v>2026-03-04T05:06:07</v></c></row>"#,
    );
    let (blocks, truncated) = read(&workbook(&[("P&amp;L!", data)], strings, &[]));
    assert!(!truncated);
    assert_eq!(
        shape(&blocks),
        [(
            "P&L!!A1:D5",
            "name\t\tinline\nrich & co\t0.1000\tTRUE\t#DIV/0!\ncached\t\ttwo lines\n\n\t2026-03-04T05:06:07"
        )]
    );
}

#[test]
fn a_date_format_makes_a_number_a_date() {
    let styles = format!(
        r#"<styleSheet {NS}><numFmts><numFmt numFmtId="164" formatCode="dd&quot; of &quot;mmm yyyy"/><numFmt numFmtId="165" formatCode="[Red]0.00"/></numFmts><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/><xf numFmtId="22"/><xf numFmtId="45"/></cellXfs></styleSheet>"#
    );
    let cells: String = [
        (0, "45292"),
        (1, "45292"),
        (2, "45293"),
        (3, "45292"),
        (4, "45292.25"),
        (5, "0.5"),
    ]
    .iter()
    .map(|(s, v)| format!("<c s=\"{s}\"><v>{v}</v></c>"))
    .collect();
    let data = format!("<row>{cells}</row>");
    let (blocks, truncated) = read(&workbook(
        &[("D", &data)],
        "",
        &[("xl/styles.xml", styles.as_bytes())],
    ));
    assert!(!truncated);
    assert_eq!(
        blocks[0].text,
        "45292\t2024-01-01\t2024-01-02\t45292\t2024-01-01T06:00:00\t12:00:00"
    );

    // Styles that cannot be read leave the numbers, and say so.
    let (blocks, truncated) = read(&workbook(
        &[("D", &data)],
        "",
        &[("xl/styles.xml", b"<styleSheet></a>")],
    ));
    assert!(truncated);
    assert!(blocks[0].text.starts_with("45292\t45292\t45293"));

    // The 1904 system.
    let book = format!(
        r#"<workbook {NS}><workbookPr date1904="1"/><sheets><sheet name="D" r:id="r0"/></sheets></workbook>"#
    );
    let (blocks, _) = read(&workbook(
        &[("D", "<row><c s=\"0\"><v>43830</v></c></row>")],
        "",
        &[
            ("xl/workbook.xml", book.as_bytes()),
            (
                "xl/styles.xml",
                br#"<styleSheet><cellXfs><xf numFmtId="14"/></cellXfs></styleSheet>"#,
            ),
        ],
    ));
    assert_eq!(blocks[0].text, "2024-01-01");
}

#[test]
fn each_sheet_comes_in_windows_of_fifty_rows_from_column_a() {
    let first: String = (1..=60).map(|n| row(n, &["a"])).collect::<String>()
        // Empty rows inside a window are counted; a gap past it starts another.
        + &row(100, &["b"])
        + &row(1_000_000, &["", "c"]);
    let file = workbook(
        &[("One", &first), ("Empty", ""), ("Two", &row(2, &["z"]))],
        "",
        &[],
    );
    let (sheets, blocks, truncated) = extracted(&file, Limits::default());
    assert_eq!((sheets, truncated), (3, false));
    let locators: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    assert_eq!(
        locators,
        [
            "One!A1:A50",
            "One!A51:A100",
            "One!A1000000:B1000000",
            "Two!A2:A2"
        ]
    );
    assert_eq!(blocks[1].text.lines().count(), 50);
    assert_eq!(blocks[2].text, "\tc");
}

#[test]
fn a_row_too_long_for_a_block_is_text_alone() {
    let long = "word ".repeat(6_000);
    let strings = format!("<si><t>{long}</t></si>");
    let data = format!("<row r=\"1\">{}</row>", "<c t=\"s\"><v>0</v></c>".repeat(5));
    let (blocks, truncated) = read(&workbook(&[("L", &data)], &strings, &[]));
    assert!(!truncated && blocks.len() > 1);
    assert!(blocks.iter().all(|b| b.text.len() <= MAX_BLOCK_TEXT_BYTES));
    assert!(blocks.iter().all(|b| b.locator == "L!A1:E1"));
}

#[test]
fn a_string_that_is_not_there_is_an_empty_cell() {
    let data = r#"<row><c t="inlineStr"><is><t>a</t></is></c><c t="s"><v>7</v></c><c t="s"><v>-1</v></c><c t="s"><v>x</v></c><c t="s"><v>0</v></c></row>"#;
    let (blocks, truncated) = read(&workbook(&[("M", data)], "<si><t>b</t></si>", &[]));
    assert!(truncated);
    assert_eq!(shape(&blocks), [("M!A1:E1", "a\t\t\t\tb")]);
}

#[test]
fn rows_and_cells_out_of_place_are_left_out() {
    let data = row(2, &["kept"])
        + &row(2, &["again"])
        + &row(1, &["back"])
        + &row(2_000_000, &["past"])
        + r#"<c t="inlineStr"><is><t>loose</t></is></c>"#
        + r#"<row r="3"><c r="XFE3"><v>1</v></c><c r="B3"><v>2</v></c><c r="B3"><v>3</v></c></row>"#;
    let (blocks, truncated) = read(&sheet(&data));
    assert!(truncated);
    assert_eq!(shape(&blocks), [("Sheet1!A2:B3", "kept\n\t3")]);
}

#[test]
fn hostile_references_are_malformed() {
    for doctype in [
        r#"<!DOCTYPE worksheet [<!ENTITY x SYSTEM "file:///etc/passwd">]>"#,
        r#"<!DOCTYPE worksheet SYSTEM "http://example.invalid/a.dtd">"#,
        r#"<!DOCTYPE worksheet [<!ENTITY a "aaaaaaaaaa"><!ENTITY x "&a;&a;&a;&a;&a;&a;&a;&a;">]>"#,
        "",
    ] {
        let data = format!(
            "{doctype}<worksheet><sheetData>{}</sheetData></worksheet>",
            row(1, &["&x;"])
        );
        for part in ["xl/worksheets/sheet0.xml", "xl/sharedStrings.xml"] {
            let part = if part.ends_with("Strings.xml") {
                (part, format!("{doctype}<sst><si><t>&x;</t></si></sst>"))
            } else {
                (part, data.clone())
            };
            fails(
                &workbook(&[("S", "")], "", &[(part.0, part.1.as_bytes())]),
                "malformed",
            );
        }
    }
}

#[test]
fn a_broken_package_is_said_to_be() {
    let whole = sheet(&row(1, &["some text"]));
    for length in [0, 3, 30, whole.len() / 2, whole.len() - 1] {
        fails(&whole[..length], "malformed");
    }
    fails(b"not a zip at all", "malformed");
    let cut = format!("<worksheet><sheetData>{}", row(1, &["a"]));
    let deep = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
    for part in [cut.as_str(), "<row></c>", &deep] {
        fails(
            &workbook(
                &[("S", "")],
                "",
                &[("xl/worksheets/sheet0.xml", part.as_bytes())],
            ),
            "malformed",
        );
    }
}

#[test]
fn what_is_not_a_workbook_is_unsupported_or_encrypted() {
    fails(&archive(&[("readme.txt", b"hello")]), "unsupported");
    fails(&archive(&[]), "unsupported");
    fails(
        &archive(&[("xl/workbook.xml", b"<document><body/></document>")]),
        "unsupported",
    );
    fails(
        &archive(&[("word/document.xml", b"<document/>")]),
        "unsupported",
    );
    let rels = format!(
        r#"<Relationships><Relationship Type="{TYPES}/officeDocument" Target="xl/workbook.bin"/></Relationships>"#
    );
    fails(&archive(&[("_rels/.rels", rels.as_bytes())]), "unsupported");
    let mut ole = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
    ole.resize(4096, 0);
    fails(&ole, "encrypted");
}

/// Parts that inflate far past their cap are read as far as it and no further, and one
/// string referred to very often does not multiply.
#[test]
fn bombs_stop_at_the_caps() {
    let started = Instant::now();
    let rows = "<row><c><v>12345678</v></c></row>".repeat(2_200_000);
    let file = sheet(&rows);
    assert!(file.len() < 1024 * 1024);
    let (blocks, truncated) = read(&file);
    assert!(truncated && !blocks.is_empty());

    // The shared strings: past the part's bytes, and past the count.
    let big = format!("<si><t>{}</t></si>", "a".repeat(70 * 1024 * 1024));
    let many = "<si/>".repeat((1 << 20) + 1);
    let data = r#"<row><c t="s"><v>1048576</v></c><c t="inlineStr"><is><t>here</t></is></c></row>"#;
    for strings in [big, many] {
        let (blocks, truncated) = read(&workbook(&[("B", data)], &strings, &[]));
        assert!(truncated);
        assert_eq!(shape(&blocks), [("B!A1:B1", "\there")]);
    }

    // 16,384 references to 100 KB would be 1.6 GB.
    let strings = format!("<si><t>{}</t></si>", "a".repeat(100 * 1024));
    let data = format!("<row>{}</row>", "<c t=\"s\"><v>0</v></c>".repeat(20_000));
    let (blocks, truncated) = read(&workbook(&[("R", &data)], &strings, &[]));
    assert!(truncated);
    assert!(blocks.iter().map(|b| b.text.len()).sum::<usize>() <= 1024 * 1024 + 16_384);

    // One part under very many names shares one budget.
    let names: String = (0..2000)
        .map(|n| format!(r#"<sheet name="n{n}" r:id="r0"/>"#))
        .collect();
    let book = format!("<workbook {NS}><sheets>{names}</sheets></workbook>");
    let padded = format!("<!--{}-->{}", "a".repeat(20 * 1024 * 1024), row(1, &["x"]));
    let file = workbook(
        &[("S", &padded)],
        "",
        &[("xl/workbook.xml", book.as_bytes())],
    );
    let (sheets, blocks, truncated) = extracted(&file, patient());
    assert_eq!((sheets, truncated), (2000, true));
    assert!((1..=13).contains(&blocks.len()), "{}", blocks.len());

    let little = Limits {
        max_text_bytes: 4000,
        ..patient()
    };
    let (_, blocks, truncated) = extracted(&sheet(&rows), little);
    assert!(truncated && blocks.iter().map(|b| b.text.len()).sum::<usize>() <= 4000);
    println!("bombs: {:?}", started.elapsed());
}

#[test]
fn the_workbook_says_who_wrote_it() {
    let core = br#"<cp:coreProperties xmlns:cp="c" xmlns:dc="d" xmlns:dcterms="t"><dc:title>Budget</dc:title><dc:creator>Ayu</dc:creator><dcterms:created>2026-01-02T03:04:05Z</dcterms:created></cp:coreProperties>"#;
    let rig = Rig::new();
    let file = workbook(
        &[("S", &row(1, &["a"]))],
        "",
        &[("docProps/core.xml", core)],
    );
    let (path, hash) = rig.write("a.xlsx", &file);
    let outcome = extractor(&rig, Limits::default()).extract(&path, hash);
    assert!(matches!(outcome, ExtractionOutcome::Extracted { .. }));
    let entry = std::fs::read_to_string(&rig.cache_files()[0]).expect("entry");
    let done = entry.lines().last().expect("done");
    for field in [
        r#""title":"Budget""#,
        r#""author":"Ayu""#,
        r#""created":"2026-01-02T03:04:05Z""#,
    ] {
        assert!(done.contains(field), "{field}: {done}");
    }
}

#[test]
fn a_file_over_the_input_cap_is_too_large() {
    let mut bytes = sheet(&row(1, &["a"]));
    bytes.resize(128 * 1024 * 1024 + 1, 0);
    fails(&bytes, "too_large");
}

/// A conditional format's `numFmt` shares ids with the cells' and styles none of them.
#[test]
fn only_the_cell_formats_of_num_fmts_are_read() {
    let styles = br#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="0.00"/></numFmts><cellXfs><xf numFmtId="164"/></cellXfs><dxfs><dxf><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/></dxf></dxfs></styleSheet>"#;
    let file = workbook(
        &[("S", "<row><c s=\"0\"><v>1250</v></c></row>")],
        "",
        &[("xl/styles.xml", styles)],
    );
    let (blocks, truncated) = read(&file);
    assert_eq!((blocks[0].text.as_str(), truncated), ("1250", false));
}

#[test]
fn a_named_part_that_is_not_there_truncates() {
    let book = format!("<workbook {NS}><sheets><sheet name=\"S\" r:id=\"r\"/></sheets></workbook>");
    let rels = format!(
        r#"<Relationships><Relationship Id="r" Type="{TYPES}/worksheet" Target="s.xml"/><Relationship Id="t" Type="{TYPES}/styles" Target="styles.xml"/></Relationships>"#
    );
    let data = format!(
        "<worksheet><sheetData>{}</sheetData></worksheet>",
        row(1, &["a"])
    );
    let (blocks, truncated) = read(&archive(&[
        ("xl/workbook.xml", book.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/s.xml", data.as_bytes()),
    ]));
    assert_eq!((blocks.len(), truncated), (1, true));
}

#[test]
fn booleans_and_dates_are_taken_only_whole() {
    let data = concat!(
        r#"<row><c t="b"><v>true</v></c><c t="b"><v>false</v></c><c t="b"><v>0</v></c><c t="b"><v>yes</v></c>"#,
        r#"<c t="d"><v>2026-01-02</v></c><c t="d"><v>2026-01-02 junk text</v></c></row>"#,
    );
    let (blocks, _) = read(&sheet(data));
    assert_eq!(
        blocks[0].text,
        "TRUE\tFALSE\tFALSE\tyes\t2026-01-02\t2026-01-02 junk text"
    );
}

/// A long string referred to in every cell of many rows costs no copy past a row's room,
/// and a blank one no copy at all. The second is what the clock proves: kept as it is
/// written, one row of it took 93 s on a loaded machine, so the 40 rows are far past
/// the clock, while as built they take seconds. The first does not prove the look
/// before the copy: without it the file still ends within the clock, about half again
/// slower (measured, #258).
#[test]
fn a_string_referred_to_very_often_is_not_copied_for_every_cell() {
    let strings = format!("<si><t>{}</t></si>", "a".repeat(128 * 1024));
    let row = format!("<row>{}</row>", "<c t=\"s\"><v>0</v></c>".repeat(16_000));
    // Five times the limit of a real run, which a machine under load can use up.
    let real = |file: Vec<u8>| {
        let limits = Limits {
            wall_clock_ms: 300_000,
            ..Limits::default()
        };
        let (_, blocks, truncated) = extracted(&file, limits);
        (blocks, truncated)
    };
    let (blocks, truncated) = real(workbook(&[("R", &row.repeat(100))], &strings, &[]));
    assert!(truncated && !blocks.is_empty());
    // White space takes none of a row's room, so only its being kept as nothing stops
    // the copies.
    let blank = format!(
        "<si><t xml:space=\"preserve\">{}</t></si>",
        " ".repeat(128 * 1024)
    );
    let (blocks, truncated) = real(workbook(&[("R", &row.repeat(40))], &blank, &[]));
    assert!(blocks.is_empty() && !truncated);
}

#[test]
fn a_hidden_sheet_is_read_and_a_chart_sheet_only_counted() {
    let book = format!(
        r#"<workbook {NS}><sheets><sheet name="Hidden" state="hidden" r:id="r0"/><sheet name="Chart" r:id="c"/></sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships><Relationship Id="r0" Type="{TYPES}/worksheet" Target="worksheets/sheet0.xml"/><Relationship Id="c" Type="{TYPES}/chartsheet" Target="chartsheets/sheet1.xml"/></Relationships>"#
    );
    let file = workbook(
        &[("unused", &row(1, &["secret"]))],
        "",
        &[
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
            ("xl/chartsheets/sheet1.xml", b"<chartsheet/>"),
        ],
    );
    let (sheets, blocks, truncated) = extracted(&file, Limits::default());
    assert_eq!((sheets, truncated), (2, false));
    assert_eq!(shape(&blocks), [("Hidden!A1:A1", "secret")]);
}

#[test]
fn an_east_asian_built_in_id_is_a_date_only_where_the_file_defines_it() {
    let ids: Vec<u32> = (27..=36).chain(50..=58).collect();
    let formats: String = ids
        .iter()
        .map(|id| format!("<xf numFmtId=\"{id}\"/>"))
        .collect();
    let cells: String = (0..ids.len())
        .map(|s| format!("<c s=\"{s}\"><v>45292</v></c>"))
        .collect();
    let data = format!("<row>{cells}</row>");
    let read_under = |codes: &str| {
        let styles = format!("<styleSheet>{codes}<cellXfs>{formats}</cellXfs></styleSheet>");
        read(&workbook(
            &[("S", &data)],
            "",
            &[("xl/styles.xml", styles.as_bytes())],
        ))
    };
    let (blocks, truncated) = read_under("");
    assert_eq!(blocks[0].text, vec!["45292"; ids.len()].join("\t"));
    assert!(!truncated);

    let (blocks, _) =
        read_under(r#"<numFmts><numFmt numFmtId="27" formatCode="yyyy-mm-dd"/></numFmts>"#);
    assert!(blocks[0].text.starts_with("2024-01-01\t45292\t"));
}

#[test]
fn custom_number_formats_past_the_ceiling_truncate() {
    let read_with = |count: u32| {
        let codes: String = (0..count)
            .map(|n| format!("<numFmt numFmtId=\"{}\" formatCode=\"d\"/>", 164 + n))
            .collect();
        let styles = format!(
            "<styleSheet><numFmts>{codes}</numFmts><cellXfs><xf numFmtId=\"164\"/></cellXfs></styleSheet>"
        );
        read(&workbook(
            &[("S", "<row><c s=\"0\"><v>45292</v></c></row>")],
            "",
            &[("xl/styles.xml", styles.as_bytes())],
        ))
    };
    for (count, cut) in [(64 * 1024, false), (64 * 1024 + 1, true)] {
        let (blocks, truncated) = read_with(count);
        assert_eq!((blocks[0].text.as_str(), truncated), ("2024-01-01", cut));
    }
}
