//! The PDF worker as the supervisor meets it: the real binary, confined, over the
//! contract's protocol (task #257). FR-BIN-05, FR-BIN-06, FR-BIN-07, NFR-REL-03,
//! NFR-SEC-03; threat-model.md T-06. The supervisor's side is `serat-extract`'s test.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

use lopdf::{
    Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, dictionary,
};
use serat_extract_worker::contract::{
    DocumentMeta, Done, EXIT_DONE, EXIT_FAILED, FailureKind, Format, Limits, MAX_TITLE_BYTES,
    Message, PROTOCOL_VERSION, Request,
};

const WORKER: &str = env!("CARGO_BIN_EXE_serat-extract-pdf");
const FIXTURE: &[u8] = include_bytes!("fixtures/three-pages.pdf");

/// How one run ended.
#[derive(Debug)]
struct Run {
    /// Locator and text of each block.
    blocks: Vec<(String, String)>,
    terminal: Option<Message>,
    code: Option<i32>,
    signal: Option<i32>,
}

fn run_as(input: &[u8], limits: Limits, hash: &str) -> Run {
    let mut child = Command::new(WORKER)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let request = Request {
        protocol: PROTOCOL_VERSION,
        input_bytes: input.len() as u64,
        hash: hash.to_owned(),
        limits,
    };
    let mut line = serde_json::to_vec(&request).expect("request");
    line.push(b'\n');
    stdin.write_all(&line).expect("send the request");
    let mut hello = String::new();
    stdout.read_line(&mut hello).expect("hello");
    let Ok(Message::Hello { extractor, .. }) = serde_json::from_str(&hello) else {
        panic!("not a Hello: {hello}");
    };
    assert_eq!((extractor.format, extractor.version), (Format::Pdf, 2));

    let mut out = Vec::new();
    std::thread::scope(|scope| {
        // A worker that ends early breaks the pipe.
        scope.spawn(move || drop(stdin.write_all(input)));
        stdout.read_to_end(&mut out).expect("output");
    });
    let status = child.wait().expect("wait");
    let mut run = Run {
        blocks: Vec::new(),
        terminal: None,
        code: status.code(),
        signal: status.signal(),
    };
    for line in out.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
        match serde_json::from_slice(line).expect("a message") {
            Message::Block(block) => {
                block.check(Format::Pdf).expect("a good block");
                run.blocks.push((block.locator.to_string(), block.text));
            }
            terminal => run.terminal = Some(terminal),
        }
    }
    run
}

fn run(input: &[u8], limits: Limits) -> Run {
    run_as(input, limits, blake3::hash(input).to_hex().as_str())
}

fn done(run: &Run) -> Done {
    assert_eq!((run.code, run.signal), (Some(EXIT_DONE), None), "{run:?}");
    match run.terminal {
        Some(Message::Done(ref done)) => {
            assert_eq!(done.blocks as usize, run.blocks.len());
            done.check().expect("good metadata");
            done.clone()
        }
        ref other => panic!("not Done: {other:?}"),
    }
}

fn failed(run: &Run) -> FailureKind {
    assert_eq!((run.code, run.signal), (Some(EXIT_FAILED), None), "{run:?}");
    match run.terminal {
        Some(Message::Failed { kind, .. }) => kind,
        ref other => panic!("not Failed: {other:?}"),
    }
}

/// A document of one page per content stream, all sharing one font.
fn document(pages: &[Vec<u8>]) -> Document {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let kids: Vec<Object> = pages
        .iter()
        .map(|content| {
            let mut stream = Stream::new(dictionary! {}, content.clone());
            stream.compress().expect("compress");
            let content = doc.add_object(stream);
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => tree, "Contents" => content,
            })
            .into()
        })
        .collect();
    let count = kids.len() as i64;
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", root);
    doc
}

fn set_info(doc: &mut Document, info: lopdf::Dictionary) {
    let info = doc.add_object(info);
    doc.trailer.set("Info", info);
}

fn saved(mut doc: Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("save");
    bytes
}

fn text_of(words: &str) -> Vec<u8> {
    format!("BT /F1 12 Tf 72 700 Td ({words}) Tj ET").into_bytes()
}

#[test]
fn the_fixture_gives_one_block_a_page() {
    let run = run(FIXTURE, Limits::default());
    let done = done(&run);
    assert_eq!(
        (done.page_count, done.needs_ocr, done.truncated),
        (Some(3), false, false)
    );
    assert_eq!(
        done.meta,
        Some(DocumentMeta {
            title: Some("Three pages".to_owned()),
            author: Some("Serat tests".to_owned()),
            created: Some("2026-01-02T03:04:05Z".to_owned()),
            modified: None,
        })
    );
    let blocks: Vec<(&str, &str)> = run
        .blocks
        .iter()
        .map(|(at, text)| (at.as_str(), text.as_str()))
        .collect();
    assert_eq!(
        blocks,
        [
            ("p:1", "Serat fixture, page one\nThe quick brown fox"),
            ("p:2", "Second page\ntarif résumé\nlast line"),
            ("p:3", "Third page\ninside a form"),
        ]
    );
}

#[test]
fn a_page_with_no_text_needs_ocr() {
    let run = run(
        &saved(document(&[b"0 0 m 10 10 l S".to_vec()])),
        Limits::default(),
    );
    let done = done(&run);
    assert_eq!(
        (done.blocks, done.needs_ocr, done.page_count),
        (0, true, Some(1))
    );
}

#[test]
fn a_password_fails_and_permissions_alone_do_not() {
    for (user_password, readable) in [("secret", false), ("", true)] {
        let mut doc = document(&[text_of("sealed words")]);
        set_info(
            &mut doc,
            dictionary! { "Title" => Object::string_literal("sealed title") },
        );
        doc.trailer.set(
            "ID",
            vec![
                Object::string_literal("0123456789abcdef"),
                Object::string_literal("0123456789abcdef"),
            ],
        );
        let state = EncryptionState::try_from(EncryptionVersion::V2 {
            document: &doc,
            owner_password: "owner",
            user_password,
            key_length: 128,
            permissions: Permissions::default(),
        })
        .expect("state");
        doc.encrypt(&state).expect("encrypt");
        let run = run(&saved(doc), Limits::default());
        if readable {
            done(&run);
            assert_eq!(run.blocks[0].1, "sealed words");
            let title = done(&run).meta.and_then(|meta| meta.title);
            assert_eq!(title.as_deref(), Some("sealed title"));
        } else {
            assert_eq!(failed(&run), FailureKind::Encrypted);
        }
    }
}

#[test]
fn what_is_not_a_pdf_is_malformed() {
    for input in [
        &b""[..],
        b"%",
        b"%PDF-1.7\n",
        b"%PDF-1.7\n%%EOF\n",
        b"PK\x03\x04 not a pdf",
    ] {
        assert_eq!(
            failed(&run(input, Limits::default())),
            FailureKind::Malformed,
            "{input:?}"
        );
    }
}

/// Whatever is done to the bytes, the worker answers: no signal, a terminal message.
fn answers(input: &[u8], what: &str) {
    let run = run(input, Limits::default());
    match run.terminal {
        Some(Message::Done(_)) => {
            done(&run);
        }
        Some(Message::Failed { .. }) => {
            failed(&run);
        }
        _ => panic!("{what}: {run:?}"),
    }
}

#[test]
fn a_truncated_file_is_answered_at_every_length() {
    for length in 0..FIXTURE.len() {
        answers(&FIXTURE[..length], &format!("cut at {length}"));
    }
}

/// Fuzz-like and repeatable: xorshift from a fixed seed.
#[test]
fn a_damaged_file_is_answered() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    const PIECES: [&[u8]; 8] = [
        b"<<",
        b"[",
        b" 0 R ",
        b"-1",
        b"99999999999",
        b"endobj",
        b"/Kids",
        b"(",
    ];
    for round in 0..1500 {
        let mut input = FIXTURE.to_vec();
        for _ in 0..=next(4) {
            let at = next(input.len());
            match next(3) {
                0 => input[at] ^= 1 << next(8),
                1 => {
                    input.splice(at..at, PIECES[next(PIECES.len())].iter().copied());
                }
                _ => {
                    let end = (at + next(40)).min(input.len());
                    input.drain(at..end);
                }
            }
        }
        answers(&input, &format!("round {round}"));
    }
}

/// A file made of `objects`, numbered from 1, with a classic cross-reference table.
fn raw(objects: &[Vec<u8>], size: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    for (number, body) in (1..).zip(objects) {
        offsets.push(out.len());
        out.extend(format!("{number} 0 obj\n").bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes(),
    );
    out
}

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
const TREE: &[u8] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
const PAGE: &[u8] = b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>";

#[test]
fn deep_nesting_is_answered() {
    for open in ["[", "<< /A "] {
        let deep = open.repeat(1_000_000).into_bytes();
        let file = raw(
            &[CATALOG.to_vec(), TREE.to_vec(), PAGE.to_vec(), deep.clone()],
            "5",
        );
        answers(&file, open);
        // The same, inside a content stream.
        answers(&saved(document(&[deep])), open);
    }
}

#[test]
fn a_huge_cross_reference_is_answered() {
    for size in ["0", "4294967295", "99999999999999999999"] {
        answers(
            &raw(&[CATALOG.to_vec(), TREE.to_vec()], size),
            &format!("/Size {size}"),
        );
    }
    let table = b"%PDF-1.5\nxref\n0 4000000000\n0000000000 65535 f \ntrailer\n<< /Size 1 >>\nstartxref\n9\n%%EOF\n";
    answers(table, "a subsection of four billion");
    let stream = b"%PDF-1.5\n1 0 obj\n<< /Type /XRef /Size 4294967295 /Index [0 4294967295] /W [1 4 2] /Root 1 0 R /Length 7 >>\nstream\n\x01\0\0\0\x09\0\0\nendstream\nendobj\nstartxref\n9\n%%EOF\n";
    answers(stream, "an xref stream of four billion");
}

#[test]
fn reference_and_object_stream_loops_end() {
    // A length that is itself, and two that are each other's.
    for bodies in [
        vec![b"<< /Length 4 0 R >>\nstream\nx\nendstream".to_vec()],
        vec![
            b"<< /Length 5 0 R >>\nstream\nx\nendstream".to_vec(),
            b"<< /Length 4 0 R >>\nstream\nx\nendstream".to_vec(),
        ],
    ] {
        let mut objects = vec![CATALOG.to_vec(), TREE.to_vec(), PAGE.to_vec()];
        objects.extend(bodies);
        answers(&raw(&objects, "9"), "a length loop");
    }
    // Objects 2 and 3 are said to be inside each other.
    let mut file = b"%PDF-1.5\n".to_vec();
    let catalog = file.len();
    file.extend(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let xref = file.len();
    let mut entries = vec![0u8, 0, 0, 0, 0, 0xff, 0xff];
    entries.push(1);
    entries.extend(u32::try_from(catalog).expect("short").to_be_bytes());
    entries.extend([0, 0]);
    for container in [3u32, 2] {
        entries.push(2);
        entries.extend(container.to_be_bytes());
        entries.extend([0, 0]);
    }
    entries.push(1);
    entries.extend(u32::try_from(xref).expect("short").to_be_bytes());
    entries.extend([0, 0]);
    file.extend(
        format!(
            "4 0 obj\n<< /Type /XRef /Size 5 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            entries.len()
        )
        .bytes(),
    );
    file.extend(&entries);
    file.extend(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").bytes());
    answers(&file, "an object stream loop");

    // Forms that draw themselves.
    let mut doc = document(&[b"/Fm Do /Fm Do".to_vec()]);
    let form = doc.new_object_id();
    let resources = dictionary! { "XObject" => dictionary! { "Fm" => form } };
    let mut stream = Stream::new(
        dictionary! { "Subtype" => "Form", "Resources" => resources.clone() },
        b"/Fm Do ".repeat(100),
    );
    stream.compress().expect("compress");
    doc.objects.insert(form, stream.into());
    let tree = doc
        .catalog()
        .and_then(|c| c.get(b"Pages")?.as_reference())
        .expect("tree");
    doc.get_dictionary_mut(tree)
        .expect("tree")
        .set("Resources", resources);
    let run = run(&saved(doc), Limits::default());
    let done = done(&run);
    assert_eq!((done.truncated, done.needs_ocr), (true, false));
}

/// A one-page document whose only font is `font`, with `content`.
fn with_font(font: lopdf::Dictionary, content: &[u8]) -> Vec<u8> {
    let mut doc = document(&[content.to_vec()]);
    let font = doc.add_object(font);
    let tree = doc
        .catalog()
        .and_then(|c| c.get(b"Pages")?.as_reference())
        .expect("tree");
    doc.get_dictionary_mut(tree).expect("tree").set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    saved(doc)
}

/// Glyph numbers are not characters: no `ToUnicode` map, no text, and said so.
#[test]
fn a_composite_font_without_a_unicode_map_is_left_out_and_said_to_be() {
    // "Hello" as the glyph numbers of an Identity font, and a CMap lopdf does not read.
    for (encoding, content) in [
        ("Identity-H", "<002B0048004F004F0052>"),
        ("Identity-V", "<002B0048004F004F0052>"),
        ("90ms-RKSJ-H", "<82A082A2>"),
    ] {
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Subset",
            "Encoding" => encoding,
        };
        let content = format!("BT /F1 12 Tf {content} Tj ET");
        let run = run(&with_font(font, content.as_bytes()), Limits::default());
        let done = done(&run);
        assert_eq!(
            (done.blocks, done.truncated, done.needs_ocr),
            (0, true, false),
            "{encoding}: {run:?}"
        );
    }
}

#[test]
fn a_code_a_partial_unicode_map_leaves_out_is_dropped_and_said_to_be() {
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        /CMapName /Adobe-Identity-UCS def\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        2 beginbfchar <0001> <0048> <0002> <0069> endbfchar\n\
        endcmap CMapName currentdict /CMap defineresource pop end end\n";
    let mut doc = document(&[b"BT /F1 12 Tf <000100090002> Tj ET".to_vec()]);
    let map = doc.add_object(Stream::new(dictionary! {}, cmap.to_vec()));
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "Encoding" => "Identity-H", "ToUnicode" => map,
    });
    let tree = doc
        .catalog()
        .and_then(|c| c.get(b"Pages")?.as_reference())
        .expect("tree");
    doc.get_dictionary_mut(tree).expect("tree").set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    let run = run(&saved(doc), Limits::default());
    assert!(done(&run).truncated);
    assert_eq!(run.blocks, [("p:1".to_owned(), "Hi".to_owned())]);
}

#[test]
fn restoring_the_graphics_state_restores_the_font() {
    let unread = dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "Encoding" => "Identity-H",
    };
    let mut doc = document(&[
        b"BT /F1 12 Tf (before) Tj ET q BT /F2 12 Tf <0001> Tj ET Q BT 0 -20 Td (after) Tj ET"
            .to_vec(),
    ]);
    let unread = doc.add_object(unread);
    let tree = doc
        .catalog()
        .and_then(|c| c.get(b"Pages")?.as_reference())
        .expect("tree");
    let fonts = doc
        .get_dictionary_mut(tree)
        .and_then(|tree| tree.get_mut(b"Resources")?.as_dict_mut())
        .and_then(|resources| resources.get_mut(b"Font")?.as_dict_mut())
        .expect("fonts");
    fonts.set("F2", unread);
    let run = run(&saved(doc), Limits::default());
    assert!(done(&run).truncated);
    assert_eq!(run.blocks, [("p:1".to_owned(), "before\nafter".to_owned())]);
}

/// Past the 64 MiB one stream may expand to.
fn bomb() -> Vec<u8> {
    vec![b' '; 70 * 1024 * 1024]
}

#[test]
fn a_page_past_the_stream_cap_is_left_out_and_said_to_be() {
    let run = run(
        &saved(document(&[bomb(), text_of("after it")])),
        Limits::default(),
    );
    let done = done(&run);
    assert_eq!((done.truncated, done.needs_ocr), (true, false));
    assert_eq!(run.blocks, [("p:2".to_owned(), "after it".to_owned())]);
}

/// Written by hand: `lopdf`'s writer leaves object streams out.
#[test]
fn an_object_stream_past_the_cap_is_unsupported() {
    let mut body = b"9 0 ".to_vec();
    body.extend(bomb());
    let mut stream = Stream::new(dictionary! {}, body);
    stream.compress().expect("compress");
    let mut object = format!(
        "<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n",
        stream.content.len()
    )
    .into_bytes();
    object.extend(&stream.content);
    object.extend(b"\nendstream");
    let file = raw(
        &[CATALOG.to_vec(), TREE.to_vec(), PAGE.to_vec(), object],
        "5",
    );
    assert_eq!(
        failed(&run(&file, Limits::default())),
        FailureKind::Unsupported
    );
}

#[test]
fn the_limits_on_output_truncate() {
    let pages: Vec<Vec<u8>> = (1..=5).map(|n| text_of(&format!("page {n}"))).collect();
    let file = saved(document(&pages));
    for limits in [
        Limits {
            max_blocks: 2,
            ..Limits::default()
        },
        Limits {
            max_text_bytes: 12,
            ..Limits::default()
        },
        Limits {
            max_stream_bytes: 4 * 1024 + 200,
            ..Limits::default()
        },
    ] {
        let run = run(&file, limits);
        let done = done(&run);
        assert!(done.truncated && done.blocks == 2, "{limits:?}: {run:?}");
        assert_eq!(done.page_count, Some(5));
    }
}

#[test]
fn a_long_page_is_split_under_one_locator() {
    let run = run(
        &saved(document(&[text_of(&"many words ".repeat(20_000))])),
        Limits::default(),
    );
    assert!(done(&run).blocks > 1);
    assert!(run.blocks.iter().all(|(at, _)| at == "p:1"));
}

#[test]
fn a_file_over_the_input_cap_or_not_as_asked_is_refused() {
    let small = Limits {
        max_input_bytes: 10,
        ..Limits::default()
    };
    assert_eq!(failed(&run(FIXTURE, small)), FailureKind::TooLarge);
    let other = blake3::hash(b"other").to_hex();
    assert_eq!(
        failed(&run_as(FIXTURE, Limits::default(), other.as_str())),
        FailureKind::ContentChanged
    );
}

/// The child's own `RLIMIT_AS`: a refused allocation aborts, which the supervisor
/// records as `crashed`.
#[test]
fn past_the_memory_cap_the_worker_aborts() {
    let limits = Limits {
        memory_bytes: 48 * 1024 * 1024,
        ..Limits::default()
    };
    let run = run(&vec![b' '; 64 * 1024 * 1024], limits);
    assert_eq!(run.signal, Some(6), "{run:?}");
    assert!(run.terminal.is_none());
}

/// Metadata is the file's to claim: over-long text is cut, control characters go, what
/// cannot be read is left out, and the text is extracted whatever it says.
#[test]
fn hostile_metadata_is_cut_or_left_out_and_never_fails_the_file() {
    let with = |info: lopdf::Dictionary| {
        let mut doc = document(&[text_of("body")]);
        set_info(&mut doc, info);
        let run = run(&saved(doc), Limits::default());
        let done = done(&run);
        assert_eq!((done.blocks, done.truncated), (1, false));
        done.meta
    };

    let mut utf16 = vec![0xfe, 0xff];
    for unit in "Zo\u{eb}\u{0}\nB".encode_utf16() {
        utf16.extend(unit.to_be_bytes());
    }
    let meta = with(dictionary! {
        "Title" => Object::string_literal("T".repeat(10 * 1024)),
        "Author" => Object::String(utf16, lopdf::StringFormat::Hexadecimal),
        "CreationDate" => Object::string_literal("yesterday"),
        "ModDate" => Object::string_literal("D:20260102030405+01'00'"),
    })
    .expect("metadata");
    assert_eq!(meta.title, Some("T".repeat(MAX_TITLE_BYTES)));
    assert_eq!(meta.author.as_deref(), Some("Zo\u{eb} B"));
    assert_eq!(meta.created, None);
    assert_eq!(meta.modified.as_deref(), Some("2026-01-02T03:04:05+01:00"));

    assert_eq!(
        with(dictionary! {
            "Title" => 7,
            "Author" => Object::Reference((999, 0)),
            "CreationDate" => Object::string_literal(""),
        }),
        None
    );

    let mut doc = document(&[text_of("body")]);
    doc.trailer.set("Info", Object::Reference((999, 0)));
    assert_eq!(done(&run(&saved(doc), Limits::default())).meta, None);
}
