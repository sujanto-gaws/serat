//! The extraction path over the 20k vault's assets (tasks #256, #260; NFR-PRF-09,
//! FR-BIN-08; TC-035, the job `prf09-extraction`, #242). Reports, gates nothing: the
//! PRD states no threshold yet (p2-gate-protocol.md §2.4).
//!
//! Over the vault the worker is the test child, which parses nothing: it confines
//! itself, reads and hashes the file and answers with one block for each line. So
//! those figures are the supervisor's floor (spawn, confinement, the pipe, checking,
//! the cache write), not a parser's cost. The generated assets are not real documents,
//! so each real worker has an arm of its own, cold and warm: PDF (#257) over a
//! three-page fixture, CSV (#292) over 20,000 generated rows, DOCX (#307) over a
//! generated document of some 200 pages, XLSX (#314) over a generated workbook of
//! 50,000 cells, PPTX (#320) over a generated deck of 300 slides, EPUB (#323) over a
//! generated book of 200 chapters, EML
//! (#324) over a generated message of 20 parts and about 2 MiB.
//!
//! Arms: cold (empty cache) one asset at a time; warm (full cache, "cache read
//! time"); cold again with four supervising threads. PNG and JPEG have no extractor.
//! Then the same assets through the queue of serat-index, to the commit of the last
//! block, with an empty cache and with a full one (a new index, the cache kept).
//! Last, NFR-PRF-03 under extraction: a note's save-to-commit time while the queue
//! writes four long documents from a stub extractor.
//!
//! ```text
//! cargo run --release -p budget --bin p2-extraction
//! ```

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use budget::{Samples, Statistic, ensure_vault};
use serat_core::{
    AssetExtractor, AssetLocator, ContentHash, ExtractedBlock, ExtractionOutcome, ExtractorVersion,
    IndexError, IndexOp, IndexWriter, NoteKind, NoteMeta, NoteParser, VaultError, VaultPath,
};
use serat_extract::Extractor;
use serat_extract::contract::{Format, Limits};
use serat_index::{ExtractionQueue, IndexHandle, QueueOptions, WriterHandle};
use serat_parse::CommonMarkParser;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

struct Root(PathBuf);

impl AssetLocator for Root {
    fn locate(&self, path: &VaultPath) -> Result<PathBuf, VaultError> {
        Ok(self.0.join(path.as_str()))
    }
}

struct Asset {
    path: VaultPath,
    hash: ContentHash,
    bytes: u64,
}

fn assets_under(root: &Path, dir: &Path, out: &mut Vec<Asset>) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(io)?
        .collect::<Result<_, _>>()
        .map_err(io)?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type().map_err(io)?.is_dir() {
            assets_under(root, &path, out)?;
        } else if path.extension().is_some_and(|e| e != "md") {
            let bytes = std::fs::read(&path).map_err(io)?;
            let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
            out.push(Asset {
                path: VaultPath::new(relative.to_string_lossy()).map_err(|e| e.to_string())?,
                hash: ContentHash::from_bytes(*blake3::hash(&bytes).as_bytes()),
                bytes: bytes.len() as u64,
            });
        }
    }
    Ok(())
}

const PDF: &[u8] =
    include_bytes!("../../../../crates/serat-extract-worker/tests/fixtures/three-pages.pdf");

/// Rows of the CSV arm's file, about 1 MiB.
const CSV_ROWS: usize = 20_000;

/// Pages of the DOCX arm's document: a heading, eight paragraphs and on every fifth
/// page a table.
const DOCX_PAGES: u32 = 200;

fn docx() -> Result<Vec<u8>, String> {
    let paragraph = |style: &str, text: &str| {
        format!("<w:p>{style}<w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
    };
    let mut body = String::new();
    for page in 1..=DOCX_PAGES {
        let heading = "<w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr>";
        body.push_str(&paragraph(heading, &format!("Section {page}")));
        for n in 0..8 {
            body.push_str(&paragraph("", &prose(page * 8 + n, 350)));
        }
        if page % 5 == 0 {
            body.push_str("<w:tbl>");
            for row in 0..10 {
                body.push_str("<w:tr>");
                for column in 0..4 {
                    let cell = paragraph("", &prose(row * 4 + column, 12));
                    let _ = write!(body, "<w:tc>{cell}</w:tc>");
                }
                body.push_str("</w:tr>");
            }
            body.push_str("</w:tbl>");
        }
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
    );
    package(&[("word/document.xml", xml)])
}

/// Rows of the XLSX arm's sheet, ten cells each.
const XLSX_ROWS: u32 = 5_000;

/// A workbook as Excel writes one: shared strings, numbers and dates by their format.
fn xlsx() -> Result<Vec<u8>, String> {
    const STRINGS: u32 = 2_000;
    let namespace = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let types = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut rows = String::new();
    for row in 1..=XLSX_ROWS {
        let _ = write!(rows, "<row r=\"{row}\">");
        for (at, column) in ('A'..='J').enumerate() {
            let n = row * 10 + at as u32;
            let _ = match at {
                0 => write!(
                    rows,
                    "<c r=\"{column}{row}\" s=\"1\"><v>{}</v></c>",
                    45_000 + row % 700
                ),
                1..=4 => write!(
                    rows,
                    "<c r=\"{column}{row}\" t=\"s\"><v>{}</v></c>",
                    n % STRINGS
                ),
                _ => write!(rows, "<c r=\"{column}{row}\"><v>{}.25</v></c>", n % 9_973),
            };
        }
        rows.push_str("</row>");
    }
    let strings: String = (0..STRINGS)
        .map(|n| format!("<si><t>{}</t></si>", prose(n, 16)))
        .collect();
    let parts = [
        (
            "xl/workbook.xml",
            format!(
                "<workbook {namespace}><sheets><sheet name=\"Ledger\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                "<Relationships><Relationship Id=\"r1\" Type=\"{types}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"r2\" Type=\"{types}/sharedStrings\" Target=\"sharedStrings.xml\"/><Relationship Id=\"r3\" Type=\"{types}/styles\" Target=\"styles.xml\"/></Relationships>"
            ),
        ),
        (
            "xl/styles.xml",
            format!(
                "<styleSheet {namespace}><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/></cellXfs></styleSheet>"
            ),
        ),
        (
            "xl/sharedStrings.xml",
            format!("<sst {namespace}>{strings}</sst>"),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!("<worksheet {namespace}><sheetData>{rows}</sheetData></worksheet>"),
        ),
    ];
    package(&parts)
}

/// Slides of the PPTX fixture.
const PPTX_SLIDES: u32 = 300;

/// A deck: each slide a title, five points, a table of 4 by 3 and a notes slide.
fn pptx() -> Result<Vec<u8>, String> {
    let namespace = "xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let types = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let paragraph =
        |text: String| format!("<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{text}</a:t></a:r></a:p>");
    let shape = |kind: &str, paragraphs: String| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"s\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"{kind}\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>{paragraphs}</p:txBody></p:sp>"
        )
    };
    let page = |root: &str, shapes: String| {
        format!("<p:{root} {namespace}><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:{root}>")
    };
    let mut parts = Vec::new();
    let (mut listed, mut rels) = (String::new(), String::new());
    for n in 1..=PPTX_SLIDES {
        let seed = n * 100;
        let points: String = (0..5).map(|p| paragraph(prose(seed + p, 60))).collect();
        let rows: String = (0..4)
            .map(|row| {
                let cells: String = (0..3)
                    .map(|cell| {
                        format!(
                            "<a:tc><a:txBody>{}</a:txBody></a:tc>",
                            paragraph(prose(seed + 10 + row * 3 + cell, 12))
                        )
                    })
                    .collect();
                format!("<a:tr h=\"1\">{cells}</a:tr>")
            })
            .collect();
        let shapes = format!(
            "{}{}<p:graphicFrame><a:graphic><a:graphicData><a:tbl>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            shape("title", paragraph(prose(seed + 50, 30))),
            shape("body", points)
        );
        let _ = write!(listed, "<p:sldId id=\"{}\" r:id=\"r{n}\"/>", 255 + n);
        let _ = write!(
            rels,
            "<Relationship Id=\"r{n}\" Type=\"{types}/slide\" Target=\"slides/slide{n}.xml\"/>"
        );
        parts.push((format!("ppt/slides/slide{n}.xml"), page("sld", shapes)));
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            format!(
                "<Relationships><Relationship Id=\"r1\" Type=\"{types}/notesSlide\" Target=\"../notesSlides/notesSlide{n}.xml\"/></Relationships>"
            ),
        ));
        parts.push((
            format!("ppt/notesSlides/notesSlide{n}.xml"),
            page("notes", shape("body", paragraph(prose(seed + 60, 300)))),
        ));
    }
    parts.push((
        "ppt/presentation.xml".to_owned(),
        format!("<p:presentation {namespace}><p:sldIdLst>{listed}</p:sldIdLst></p:presentation>"),
    ));
    parts.push((
        "ppt/_rels/presentation.xml.rels".to_owned(),
        format!("<Relationships>{rels}</Relationships>"),
    ));
    let parts: Vec<(&str, String)> = parts
        .iter()
        .map(|(name, content)| (name.as_str(), content.clone()))
        .collect();
    package(&parts)
}

/// Chapters of the EPUB fixture.
const EPUB_CHAPTERS: u32 = 200;

/// A book: each chapter a heading, two sections of four paragraphs, a list and on every
/// fifth a table.
fn epub() -> Result<Vec<u8>, String> {
    let xhtml = "xmlns=\"http://www.w3.org/1999/xhtml\"";
    let mut parts = Vec::new();
    let (mut manifest, mut spine) = (String::new(), String::new());
    for chapter in 1..=EPUB_CHAPTERS {
        let seed = chapter * 100;
        let mut body = format!("<h1>Chapter {chapter}</h1>");
        for section in 0..2 {
            let _ = write!(body, "<h2>Section {section}</h2>");
            for n in 0..4 {
                let _ = write!(body, "<p>{}</p>", prose(seed + section * 4 + n, 500));
            }
        }
        body.push_str("<ul>");
        for n in 0..5 {
            let _ = write!(body, "<li>{}</li>", prose(seed + 20 + n, 60));
        }
        body.push_str("</ul>");
        if chapter % 5 == 0 {
            body.push_str("<table>");
            for row in 0..10 {
                body.push_str("<tr>");
                for column in 0..4 {
                    let _ = write!(body, "<td>{}</td>", prose(row * 4 + column, 12));
                }
                body.push_str("</tr>");
            }
            body.push_str("</table>");
        }
        parts.push((
            format!("OEBPS/c{chapter}.xhtml"),
            format!(
                "<!DOCTYPE html><html {xhtml}><head><title>{chapter}</title></head><body>{body}</body></html>"
            ),
        ));
        let _ = write!(
            manifest,
            "<item id=\"c{chapter}\" href=\"c{chapter}.xhtml\" media-type=\"application/xhtml+xml\"/>"
        );
        let _ = write!(spine, "<itemref idref=\"c{chapter}\"/>");
    }
    parts.push((
        "META-INF/container.xml".to_owned(),
        "<container><rootfiles><rootfile full-path=\"OEBPS/book.opf\"/></rootfiles></container>"
            .to_owned(),
    ));
    parts.push((
        "OEBPS/book.opf".to_owned(),
        format!("<package><manifest>{manifest}</manifest><spine>{spine}</spine></package>"),
    ));
    let parts: Vec<(&str, String)> = parts
        .iter()
        .map(|(name, content)| (name.as_str(), content.clone()))
        .collect();
    package(&parts)
}

/// A message of 20 parts, about 2 MiB: five plain and HTML alternatives and four
/// attachments under one mixed container.
fn eml() -> Vec<u8> {
    let mut text = String::from(
        "From: a@example.org\r\nTo: b@example.org\r\nSubject: =?utf-8?Q?Quarterly_figures?=\r\n\
         Date: Fri, 25 Dec 2026 16:05:09 +0700\r\nContent-Type: multipart/mixed; boundary=out\r\n\r\n",
    );
    for n in 0..5 {
        let _ = write!(
            text,
            "--out\r\nContent-Type: multipart/alternative; boundary=alt\r\n\r\n\
             --alt\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n"
        );
        for line in 0..1_500 {
            let _ = write!(
                text,
                "{}=\r\n {}\r\n",
                prose(n * 10_000 + line, 40),
                prose(line, 30)
            );
        }
        text.push_str("--alt\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body>\r\n");
        for line in 0..1_500 {
            let _ = write!(
                text,
                "<p>{} &amp; <b>{}</b></p>\r\n",
                prose(n * 10_000 + line, 40),
                prose(line, 30)
            );
        }
        text.push_str("</body></html>\r\n--alt--\r\n");
    }
    for n in 0..4 {
        let _ = write!(
            text,
            "--out\r\nContent-Type: application/pdf; name=\"report-{n}.pdf\"\r\n\
             Content-Disposition: attachment\r\nContent-Transfer-Encoding: base64\r\n\r\n"
        );
        for _ in 0..2_800 {
            text.push_str(
                "JVBERi0xLjcKc2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2VjcmV0c2Vj\r\n",
            );
        }
    }
    text.push_str("--out--\r\n");
    text.into_bytes()
}

/// A deflated zip of these parts.
fn package(parts: &[(&str, String)]) -> Result<Vec<u8>, String> {
    let text = |e: zip::result::ZipError| e.to_string();
    let mut file = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, content) in parts {
        file.start_file(*name, options).map_err(text)?;
        file.write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    Ok(file.finish().map_err(text)?.into_inner())
}

/// Runs of each real worker's arm, each with an empty cache.
const WORKER_RUNS: usize = 100;

/// Pages of the PDF fixture.
const PDF_PAGES: f64 = 3.0;

/// A worker binary, built in release like this binary.
fn worker(name: &str) -> Result<PathBuf, String> {
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "serat-extract-worker", "--bin"])
        .arg(name)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("{name} did not build"));
    }
    // Beside this binary, in the same profile's directory.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = me.with_file_name(name);
    child
        .is_file()
        .then_some(child)
        .ok_or_else(|| "run this bin with --release".to_owned())
}

/// Extract one asset and drain its blocks. `None` if nothing claims it.
fn one(extractor: &Extractor, asset: &Asset) -> Result<Option<f64>, String> {
    let started = Instant::now();
    match extractor.extract(&asset.path, asset.hash) {
        ExtractionOutcome::Extracted { blocks, .. } => {
            for block in blocks {
                std::hint::black_box(block.map_err(|e| e.to_string())?);
            }
            Ok(Some(started.elapsed().as_secs_f64() * 1e3))
        }
        ExtractionOutcome::Unavailable => Ok(None),
        other => Err(format!("{}: {other:?}", asset.path.as_str())),
    }
}

fn serial(arm: &str, extractor: &Extractor, assets: &[Asset]) -> Result<(), String> {
    let started = Instant::now();
    let mut unavailable = 0;
    for format in Format::ALL {
        let mut samples = Samples::new();
        let (mut bytes, mut millis, mut count) = (0, 0.0, 0);
        for asset in assets
            .iter()
            .filter(|a| a.path.as_str().ends_with(&format!(".{}", format.as_str())))
        {
            if let Some(ms) = one(extractor, asset)? {
                samples.push(Duration::from_secs_f64(ms / 1e3));
                bytes += asset.bytes;
                millis += ms;
                count += 1;
            }
        }
        if count > 0 {
            println!(
                "{arm} {}: {count} assets, {bytes} bytes, p50 {:.2} ms, p95 {:.2} ms, {:.2} MiB/s",
                format.as_str(),
                samples.median(),
                samples.statistic(Statistic::P95),
                bytes as f64 / (1024.0 * 1024.0) / (millis / 1e3),
            );
        }
    }
    let total = started.elapsed();
    for asset in assets {
        let name = asset.path.as_str();
        if name.ends_with(".png") || name.ends_with(".jpg") {
            unavailable += usize::from(one(extractor, asset)?.is_none());
        }
    }
    println!(
        "{arm}: {} assets, {unavailable} with no extractor, {:.0} ms",
        assets.len(),
        total.as_secs_f64() * 1e3
    );
    Ok(())
}

/// Every asset's row in a new index, then the queue until it is idle.
fn queued(arm: &str, dir: &Path, extractor: Extractor, assets: &[Asset]) -> Result<(), String> {
    let text = |e: IndexError| e.to_string();
    let _ = std::fs::remove_dir_all(dir);
    let handle = IndexHandle::open(dir).map_err(text)?;
    let writer = handle.writer();
    for asset in assets {
        writer
            .submit(IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: asset.path.clone(),
                    hash: asset.hash,
                    kind: NoteKind::Asset,
                    size: asset.bytes,
                    mtime_ms: 0,
                },
            })
            .map_err(text)?;
    }
    writer.flush().map_err(text)?;
    let started = Instant::now();
    let queue = ExtractionQueue::start(
        dir,
        writer,
        Arc::new(extractor),
        QueueOptions {
            workers: 4,
            ..QueueOptions::default()
        },
    )
    .map_err(text)?;
    while !queue.is_idle() {
        std::thread::sleep(Duration::from_millis(2));
    }
    let ms = started.elapsed().as_secs_f64() * 1e3;
    queue.shutdown();
    let conn =
        rusqlite::Connection::open(serat_index::index_path(dir)).map_err(|e| e.to_string())?;
    let (extracted, unavailable, blocks): (u32, u32, u32) = conn
        .query_row(
            "SELECT count(*) FILTER (WHERE extract_state = 'extracted'),
                    count(*) FILTER (WHERE extract_state = 'unavailable'),
                    (SELECT count(*) FROM blocks)
               FROM assets",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|e| e.to_string())?;
    println!(
        "queue, {arm}: {} assets, {extracted} extracted, {unavailable} unavailable, \
         {blocks} blocks, {ms:.0} ms",
        assets.len()
    );
    handle.close().map_err(text)
}

/// A real worker over one file: spawn to cache entry, then the entry read.
fn worker_arm(scratch: &Path, format: Format, content: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let format_name = format.as_str();
    let binary = worker(&format.worker_name())?;
    let workers = binary.parent().ok_or("no directory")?.to_path_buf();
    let vault = scratch.join(format!("{format_name}-vault"));
    let name = format!("fixture.{format_name}");
    std::fs::create_dir_all(&vault).map_err(io)?;
    std::fs::write(vault.join(&name), content).map_err(io)?;
    let asset = Asset {
        path: VaultPath::new(name).map_err(|e| e.to_string())?,
        hash: ContentHash::from_bytes(*blake3::hash(content).as_bytes()),
        bytes: content.len() as u64,
    };
    let (mut cold, mut warm) = (Samples::new(), Samples::new());
    for run in 0..WORKER_RUNS {
        let extractor = Extractor::new(
            workers.clone(),
            scratch.join(format!("{format_name}-{run}")),
            Arc::new(Root(vault.clone())),
            Limits::default(),
        )
        .map_err(io)?;
        for samples in [&mut cold, &mut warm] {
            let ms = one(&extractor, &asset)?.ok_or("the worker is not claimed")?;
            samples.push(std::time::Duration::from_secs_f64(ms / 1e3));
        }
    }
    for (arm, samples) in [("cold", &cold), ("warm", &warm)] {
        println!(
            "{format_name} worker, {arm}: {} bytes, {WORKER_RUNS} runs, p50 {:.2} ms, p95 {:.2} ms",
            asset.bytes,
            samples.median(),
            samples.statistic(Statistic::P95),
        );
        // NFR-PRF-09 is stated per format in MiB/s and pages/s (p2-gate-protocol §2.4).
        // The PDF and PPTX fixtures have pages.
        let seconds: f64 = samples.values().iter().sum::<f64>() / 1e3;
        let runs = WORKER_RUNS as f64;
        let pages = match format {
            Format::Pdf => format!("{:.1} pages/s, ", runs * PDF_PAGES / seconds),
            Format::Pptx => format!("{:.0} pages/s, ", runs * f64::from(PPTX_SLIDES) / seconds),
            _ => String::new(),
        };
        println!(
            "{format_name} worker, {arm}: {pages}{:.3} MiB/s",
            runs * asset.bytes as f64 / (1024.0 * 1024.0) / seconds,
        );
    }
    Ok(())
}

/// An extractor that answers at once, so that the writer alone is under load.
struct Documents {
    block_bytes: usize,
}

const BLOCKS: u32 = 1_500;
const DOCUMENTS: u8 = 4;

/// Text of many different words, `bytes` long.
fn prose(seed: u32, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 16);
    let mut n = seed;
    while text.len() < bytes {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let _ = write!(text, "w{} ", (n >> 8) % 20_000);
    }
    text.truncate(bytes);
    text
}

impl AssetExtractor for Documents {
    fn claims(&self, _: &str) -> Option<ExtractorVersion> {
        Some(ExtractorVersion {
            name: "pdf",
            version: 1,
        })
    }

    fn extract(&self, _: &VaultPath, hash: ContentHash) -> ExtractionOutcome {
        let bytes = self.block_bytes;
        let first = u32::from(hash.as_bytes()[0]) * BLOCKS;
        ExtractionOutcome::Extracted {
            extractor: ExtractorVersion {
                name: "pdf",
                version: 1,
            },
            extracted_at: 0,
            page_count: Some(BLOCKS),
            needs_ocr: false,
            truncated: false,
            blocks: Box::new((0..BLOCKS).map(move |n| {
                Ok(ExtractedBlock {
                    kind: "para",
                    heading_level: None,
                    text: prose(first + n, bytes),
                    locator: format!("p:{}", n + 1),
                    heading_path: Vec::new(),
                })
            })),
        }
    }

    fn is_current(&self, _: &str, _: ContentHash) -> bool {
        true
    }
}

/// Save one note and wait for its commit.
fn save(writer: &WriterHandle, n: u32) -> Result<Duration, String> {
    let path = VaultPath::new("note.md").map_err(|e| e.to_string())?;
    let body = format!("# Note\n\nedit {n} {}\n", prose(n, 4_000));
    let parsed = CommonMarkParser
        .parse(&path, body.as_bytes())
        .map_err(|e| e.to_string())?;
    let op = IndexOp::UpsertNote {
        meta: NoteMeta {
            path,
            hash: ContentHash::from_bytes(*blake3::hash(body.as_bytes()).as_bytes()),
            kind: NoteKind::Note,
            size: body.len() as u64,
            mtime_ms: i64::from(n),
        },
        parsed: Box::new(parsed),
        unread: None,
    };
    let started = Instant::now();
    writer.submit(op).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    Ok(started.elapsed())
}

/// A note saved again and again while four documents are being written (NFR-PRF-03).
fn saves(dir: &Path, block_bytes: usize) -> Result<(), String> {
    let text = |e: IndexError| e.to_string();
    let _ = std::fs::remove_dir_all(dir);
    let handle = IndexHandle::open(dir).map_err(text)?;
    let writer = handle.writer();
    let mut alone = Samples::new();
    for n in 0..100 {
        alone.push(save(&writer, n)?);
        std::thread::sleep(Duration::from_millis(5));
    }
    for n in 1..=DOCUMENTS {
        writer
            .submit(IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: VaultPath::new(format!("{n}.pdf")).map_err(|e| e.to_string())?,
                    hash: ContentHash::from_bytes([n; 32]),
                    kind: NoteKind::Asset,
                    size: 1,
                    mtime_ms: 0,
                },
            })
            .map_err(text)?;
    }
    writer.flush().map_err(text)?;
    let started = Instant::now();
    let queue = ExtractionQueue::start(
        dir,
        handle.writer(),
        Arc::new(Documents { block_bytes }),
        QueueOptions {
            workers: 4,
            ..QueueOptions::default()
        },
    )
    .map_err(text)?;
    let mut during = Samples::new();
    let mut n = 100;
    while !queue.is_idle() {
        during.push(save(&writer, n)?);
        n += 1;
        std::thread::sleep(Duration::from_millis(5));
    }
    let seconds = started.elapsed().as_secs_f64();
    queue.shutdown();
    println!(
        "save while {DOCUMENTS} x {BLOCKS} blocks of {block_bytes} B are written: p95 {:.1} ms, \
         max {:.1} ms over {} saves ({:.1} ms p95 alone); extraction took {seconds:.1} s",
        during.statistic(Statistic::P95),
        during.max(),
        during.len(),
        alone.statistic(Statistic::P95),
    );
    handle.close().map_err(text)
}

fn run() -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let mut assets = Vec::new();
    assets_under(&vault.path, &vault.path.join("assets"), &mut assets)?;
    #[cfg(unix)]
    let child = worker("serat-extract-spike")?;

    // Outside the vault, so a run leaves it as it found it.
    let scratch = std::env::temp_dir().join(format!("serat-p2-extraction-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let workers = scratch.join("ok");
    std::fs::create_dir_all(&workers).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    for format in Format::ALL {
        std::os::unix::fs::symlink(&child, workers.join(format.worker_name()))
            .map_err(|e| e.to_string())?;
    }
    let extractor = |cache: &str| {
        Extractor::new(
            workers.clone(),
            scratch.join(cache),
            Arc::new(Root(vault.path.clone())),
            Limits::default(),
        )
        .map_err(|e| e.to_string())
    };

    let serially = extractor("serial")?;
    serial("cold", &serially, &assets)?;
    serial("warm", &serially, &assets)?;

    let four = extractor("four")?;
    let next = AtomicUsize::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| {
        let work = || -> Result<(), String> {
            while let Some(asset) = assets.get(next.fetch_add(1, Ordering::Relaxed)) {
                one(&four, asset)?;
            }
            Ok(())
        };
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        threads
            .into_iter()
            .try_for_each(|t| t.join().map_err(|_| "a thread panicked".to_owned())?)
    })?;
    println!(
        "cold, 4 threads: {} assets, {:.0} ms",
        assets.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    worker_arm(&scratch, Format::Pdf, PDF)?;
    let csv = "2026-01-02,a description of a purchase,42.50,paid\n".repeat(CSV_ROWS);
    worker_arm(&scratch, Format::Csv, csv.as_bytes())?;
    worker_arm(&scratch, Format::Docx, &docx()?)?;
    worker_arm(&scratch, Format::Xlsx, &xlsx()?)?;
    worker_arm(&scratch, Format::Pptx, &pptx()?)?;
    worker_arm(&scratch, Format::Epub, &epub()?)?;
    worker_arm(&scratch, Format::Eml, &eml())?;
    let index = scratch.join("index");
    queued("cold", &index, extractor("queue")?, &assets)?;
    queued("warm", &index, extractor("queue")?, &assets)?;
    for block_bytes in [500, 3_000] {
        saves(&scratch.join("save-index"), block_bytes)?;
    }
    std::fs::remove_dir_all(&scratch).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    if !cfg!(target_os = "linux") {
        println!("skipped: a worker can only be confined on Linux so far");
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("p2-extraction: {e}");
            ExitCode::FAILURE
        }
    }
}
