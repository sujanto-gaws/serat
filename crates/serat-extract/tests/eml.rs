//! The supervisor and the real EML worker together (task #324): messages built here
//! and the hostile ones through a confined child. FR-BIN-05, FR-BIN-06, FR-BIN-07,
//! NFR-REL-03, NFR-SEC-03.
#![cfg(target_os = "linux")]

mod support;

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Instant;

use serat_core::{AssetExtractor, ExtractedBlock, ExtractionOutcome};
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use support::{Rig, Root, texts, worker_binary};

const MIB: usize = 1024 * 1024;

fn extractor(rig: &Rig) -> Extractor {
    let workers = rig.dir.path().join("installed");
    if !workers.exists() {
        std::fs::create_dir(&workers).expect("workers");
        std::os::unix::fs::symlink(
            worker_binary("serat-extract-eml"),
            workers.join("serat-extract-eml"),
        )
        .expect("link");
    }
    Extractor::new(
        workers,
        rig.serat(),
        Arc::new(Root(rig.vault())),
        Limits::default(),
    )
    .expect("extractor")
}

/// The blocks of an extraction that succeeded, and whether it was truncated.
fn read(bytes: &[u8]) -> (Vec<ExtractedBlock>, bool) {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.eml", bytes);
    match extractor(&rig).extract(&path, hash) {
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

/// `(locator, text)` of each block but the header's.
fn bodies(blocks: &[ExtractedBlock]) -> Vec<(&str, &str)> {
    blocks
        .iter()
        .filter(|b| b.kind != "heading" && !b.text.starts_with("From: "))
        .map(|b| (b.locator.as_str(), b.text.as_str()))
        .collect()
}

fn message(headers: &str, body: &str) -> Vec<u8> {
    format!("From: a@example.org\r\nSubject: s\r\n{headers}\r\n{body}").into_bytes()
}

/// A multipart of `subtype`; each part is its header lines, a blank line and its body.
fn multipart(subtype: &str, boundary: &str, parts: &[String]) -> String {
    let mut text = format!("Content-Type: multipart/{subtype}; boundary=\"{boundary}\"\r\n\r\n");
    for part in parts {
        let _ = write!(text, "--{boundary}\r\n{part}\r\n");
    }
    let _ = write!(text, "--{boundary}--\r\n");
    text
}

fn part(headers: &str, body: &str) -> String {
    format!("{headers}\r\n\r\n{body}")
}

/// The fixture: plain and HTML alternatives, a PDF attached and a message attached.
fn fixture() -> Vec<u8> {
    let alternative = multipart(
        "alternative",
        "alt",
        &[
            part(
                "Content-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable",
                "Caf=E9 at nine.=\r\n Bring the plan.\r\n\r\nAyu",
            ),
            part(
                "Content-Type: text/html; charset=utf-8",
                "<p>the other form</p>",
            ),
        ],
    );
    let forwarded = "From: budi@example.org\r\nSubject: =?utf-8?Q?Earlier_note?=\r\nContent-Type: text/plain\r\n\r\nInside the forwarded message.";
    let mixed = multipart(
        "mixed",
        "out",
        &[
            alternative.trim_end().to_owned(),
            part(
                "Content-Type: application/pdf; name=\"plan.pdf\"\r\nContent-Disposition: attachment; filename*=UTF-8''rencana%20%C3%A9.pdf\r\nContent-Transfer-Encoding: base64",
                "JVBERi0xLjcKc2VjcmV0",
            ),
            part("Content-Type: message/rfc822", forwarded),
        ],
    );
    format!(
        "Return-Path: <x@example.org>\r\nFrom: =?utf-8?B?QXl1?= <ayu@example.org>\r\nTo: tim@example.org,\r\n\tbudi@example.org\r\nCc: cici@example.org\r\nBcc: hidden@example.org\r\nDate: Fri, 25 Dec 2026 16:05:09 +0700\r\nSubject: =?UTF-8?Q?Rapat_pagi_=E2=80?=\r\n =?UTF-8?Q?=94_Senin?=\r\nMessage-ID: <1@example.org>\r\nMIME-Version: 1.0\r\n{mixed}"
    )
    .into_bytes()
}

#[test]
fn the_fixture_is_read_part_by_part() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.eml", &fixture());
    let outcome = extractor(&rig).extract(&path, hash);
    let ExtractionOutcome::Extracted {
        truncated, blocks, ..
    } = outcome
    else {
        panic!("not extracted: {outcome:?}");
    };
    assert!(!truncated);
    let blocks: Vec<ExtractedBlock> = blocks.map(|b| b.expect("readable")).collect();
    let subject = "Rapat pagi \u{2014} Senin";
    let inner = format!("{subject}/Earlier note");
    // 1 mixed, 2 alternative, 3 plain, 4 HTML, 5 PDF, 6 the message.
    assert_eq!(
        shape(&blocks),
        [
            ("heading", "sec:1", String::new(), subject),
            (
                "para",
                "sec:1",
                subject.to_owned(),
                "From: Ayu <ayu@example.org>\nTo: tim@example.org,\u{20}budi@example.org\nCc: cici@example.org\nDate: Fri, 25 Dec 2026 16:05:09 +0700\nMessage-ID: <1@example.org>",
            ),
            (
                "para",
                "sec:3",
                subject.to_owned(),
                "Caf\u{e9} at nine. Bring the plan.\n\nAyu"
            ),
            (
                "para",
                "sec:5",
                subject.to_owned(),
                "Attachment: rencana \u{e9}.pdf (application/pdf, 15 bytes)"
            ),
            ("heading", "sec:6", subject.to_owned(), "Earlier note"),
            ("para", "sec:6", inner.clone(), "From: budi@example.org"),
            ("para", "sec:6", inner, "Inside the forwarded message."),
        ]
    );
}

#[test]
fn html_is_read_when_there_is_no_plain_text() {
    let html = "<!DOCTYPE html [<!ENTITY lol 'lollol'>]><html><head><title>t</title><style>p{a:'<p>'}</style></head><body bgcolor=white><!-- <p>gone --><h2>News</h2><p>Price &lt; 3 &amp; rising&nbsp&hellip; &#x93;so&#148; &lol; x < y<br>next<ul><li>one<li>two</ul><table><tr><td>a<td>b</tr><tr><td>c</td></tr></table><script>if (a</b) '</p>'</script><p title='>'>last</div></p>";
    let alternative = multipart(
        "alternative",
        "b",
        &[
            part("Content-Type: text/plain", " \r\n"),
            part("Content-Type: text/html", html),
        ],
    );
    let (blocks, truncated) = read(&message(&alternative, ""));
    assert!(!truncated);
    assert_eq!(
        shape(&blocks)[2..],
        [
            ("heading", "sec:3", "s".to_owned(), "News"),
            (
                "para",
                "sec:3",
                "s/News".to_owned(),
                "Price < 3 & rising\u{a0}\u{2026} \u{201c}so\u{201d} &lol; x < y\nnext\none\ntwo\na\tb\nc\nlast"
            ),
        ]
    );
}

#[test]
fn an_attached_text_file_is_not_the_body() {
    let mixed = multipart(
        "mixed",
        "b",
        &[
            part(
                "Content-Type: text/plain\r\nContent-Disposition: attachment; filename=\"=?utf-8?q?n=C3=B6tes=2Etxt?=\"",
                "SECRET",
            ),
            part("Content-Type: text/plain", "the body"),
            part(
                "Content-Type: image/png\r\nContent-Disposition: inline",
                "png",
            ),
            part("Content-Type: text/calendar", "BEGIN:VCALENDAR"),
        ],
    );
    let (blocks, truncated) = read(&message(&mixed, ""));
    assert!(!truncated);
    assert_eq!(
        bodies(&blocks),
        [
            ("sec:2", "Attachment: n\u{f6}tes.txt (text/plain, 6 bytes)"),
            ("sec:3", "the body"),
        ]
    );
}

#[test]
fn what_is_signed_is_read_and_what_is_encrypted_is_not() {
    let signed = multipart(
        "signed",
        "s",
        &[
            part("Content-Type: text/plain", "signed words"),
            part(
                "Content-Type: application/pkcs7-signature; name=smime.p7s",
                "sig",
            ),
        ],
    );
    let (blocks, truncated) = read(&message(&signed, ""));
    assert!(!truncated);
    assert_eq!(bodies(&blocks)[0], ("sec:2", "signed words"));

    let sealed = multipart(
        "encrypted",
        "e",
        &[
            part("Content-Type: application/pgp-encrypted", "Version: 1"),
            part("Content-Type: text/plain", "not to be read"),
        ],
    );
    let (blocks, truncated) = read(&message(&sealed, ""));
    assert!(truncated);
    assert_eq!(bodies(&blocks), []);

    let enveloped = message(
        "Content-Type: application/pkcs7-mime; name=smime.p7m\r\n",
        "MIAG",
    );
    let (blocks, truncated) = read(&enveloped);
    assert!(truncated);
    assert_eq!(blocks.len(), 3, "{blocks:?}");
}

#[test]
fn line_endings_may_be_mixed() {
    let text = "Subject: s\nContent-Type: multipart/mixed;\r\n boundary=b\n\npreamble\r\n--b\nContent-Type: text/plain\r\n\nfirst\nsecond\r\n--b\r\n\r\nthird\n--b--\r\nepilogue";
    let (blocks, truncated) = read(text.as_bytes());
    assert!(!truncated);
    assert_eq!(
        bodies(&blocks),
        [("sec:2", "first\nsecond"), ("sec:3", "third")]
    );
}

#[test]
fn an_unknown_charset_is_flagged_only_when_text_is_lost() {
    let ascii = message("Content-Type: text/plain; charset=x-klingon\r\n", "plain");
    let (blocks, truncated) = read(&ascii);
    assert!(!truncated);
    assert_eq!(bodies(&blocks), [("sec:1", "plain")]);
    let mut lost = message("Content-Type: text/plain; charset=x-klingon\r\n", "q");
    lost.push(0xff);
    let (blocks, truncated) = read(&lost);
    assert!(truncated);
    assert_eq!(bodies(&blocks), [("sec:1", "q\u{fffd}")]);
}

#[test]
fn a_header_bomb_is_cut() {
    let mut text = String::from("Subject: start\r\n");
    text.push_str(&" more\r\n".repeat(3 * MIB / 7));
    text.push_str("\r\nthe body");
    let (blocks, truncated) = read(text.as_bytes());
    assert!(truncated);
    let subject: usize = blocks
        .iter()
        .filter(|b| b.kind == "heading")
        .map(|b| b.text.len())
        .sum();
    assert!((MIB / 2..=MIB).contains(&subject), "{subject}");
    assert_eq!(blocks.last().map(|b| b.text.as_str()), Some("the body"));

    // One line far over the line cap.
    let long = format!("Subject: {}\r\n\r\n", "x".repeat(MIB));
    let (blocks, truncated) = read(long.as_bytes());
    assert!(truncated);
    assert!(blocks[0].text.len() < 64 * 1024);
}

#[test]
fn ten_thousand_parts_are_read_to_the_ceiling() {
    let parts: Vec<String> = (0..10_000).map(|n| format!("\r\npart {n}")).collect();
    let (blocks, truncated) = read(&message(&multipart("mixed", "b", &parts), ""));
    assert!(truncated);
    let bodies = bodies(&blocks);
    assert_eq!(bodies.len(), 999);
    assert_eq!(bodies.last(), Some(&("sec:1000", "part 998")));
}

#[test]
fn nesting_stops_at_the_ceilings() {
    let mut text = String::from("Subject: core\r\n\r\ncore");
    for n in 0..100 {
        text = format!("Subject: {n}\r\nContent-Type: message/rfc822\r\n\r\n{text}");
    }
    let (blocks, truncated) = read(text.as_bytes());
    assert!(truncated);
    // The message and the one attached to it.
    let subjects: Vec<&str> = blocks
        .iter()
        .filter(|b| b.kind == "heading")
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(subjects, ["99", "98"]);

    let mut inner = part("Content-Type: text/plain", "too deep");
    for n in 0..100 {
        inner = multipart("mixed", &format!("b{n}"), &[inner]);
    }
    let (blocks, truncated) = read(&message(&inner, ""));
    assert!(truncated);
    assert_eq!(bodies(&blocks), []);
}

#[test]
fn a_body_is_cut_at_the_decoded_ceilings() {
    // "word " five times is 25 bytes; 48 of the encoded form are 36 of text.
    let line = "d29yZCB3b3JkIHdvcmQgd29yZCB3b3JkIHdvcmQgd29yZCA=\r\n";
    // 17 MiB decoded each.
    let encoded = line.repeat(17 * MIB / 36);
    let one = part(
        "Content-Type: text/plain\r\nContent-Transfer-Encoding: base64",
        &encoded,
    );
    let five: Vec<String> = vec![one; 5];
    let started = Instant::now();
    let (blocks, truncated) = read(&message(&multipart("mixed", "b", &five), ""));
    assert!(truncated);
    let total: usize = bodies(&blocks).iter().map(|(_, text)| text.len()).sum();
    assert!((63 * MIB..=64 * MIB).contains(&total), "{total}");
    let first: usize = bodies(&blocks)
        .iter()
        .filter(|(at, _)| *at == "sec:2")
        .map(|(_, text)| text.len())
        .sum();
    assert!((15 * MIB..=16 * MIB).contains(&first), "{first}");
    assert!(started.elapsed().as_secs() < 60);
}

#[test]
fn a_boundary_that_never_closes_keeps_the_text() {
    let text = message(
        "Content-Type: multipart/mixed; boundary=b\r\n",
        "--b\r\n\r\nstill here",
    );
    let (blocks, truncated) = read(&text);
    assert!(truncated);
    assert_eq!(bodies(&blocks), [("sec:2", "still here")]);
    // And one that never opens, or is not named.
    for headers in [
        "Content-Type: multipart/mixed; boundary=other\r\n",
        "Content-Type: multipart/mixed\r\n",
    ] {
        let (blocks, truncated) = read(&message(headers, "lost"));
        assert!(truncated);
        assert_eq!(bodies(&blocks), []);
    }
}

#[test]
fn encoded_word_bombs_are_read_once() {
    let words = "=?utf-8?q?a?= ".repeat(60_000);
    let broken = "=?utf-8?q?".repeat(60_000);
    let text = format!("Subject: {words}\r\nTo: {broken}\r\n\r\n");
    let started = Instant::now();
    // Over the line cap, so both are cut.
    let (blocks, truncated) = read(text.as_bytes());
    assert!(truncated);
    assert!(blocks[0].text.starts_with("aaaa"));
    let folded = format!("Subject: {}\r\n\r\n", "=?utf-8?q?a?=\r\n ".repeat(60_000));
    let (blocks, truncated) = read(folded.as_bytes());
    assert!(!truncated);
    assert_eq!(blocks[0].text.len(), 60_000);
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn many_tags_and_unclosed_ones_are_read() {
    let html = format!(
        "{}deep{}",
        "<div>".repeat(200_000),
        "</nope>".repeat(200_000)
    );
    let started = Instant::now();
    let (blocks, truncated) = read(&message("Content-Type: text/html\r\n", &html));
    assert!(!truncated);
    assert_eq!(bodies(&blocks), [("sec:1", "deep")]);
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn a_named_part_is_listed_even_when_its_text_is_read() {
    let mixed = multipart(
        "mixed",
        "b",
        &[
            part(
                "Content-Type: text/plain; name=notes.txt\r\nContent-Disposition: inline",
                "the notes",
            ),
            part(
                "Content-Type: message/rfc822; name=old.eml\r\nContent-Disposition: attachment",
                "Subject: old\r\n\r\nwords",
            ),
        ],
    );
    let (blocks, truncated) = read(&message(&mixed, ""));
    assert!(!truncated);
    assert_eq!(
        bodies(&blocks),
        [
            ("sec:2", "Attachment: notes.txt (text/plain, 9 bytes)"),
            ("sec:2", "the notes"),
            ("sec:3", "Attachment: old.eml (message/rfc822, 21 bytes)"),
            ("sec:3", "words"),
        ]
    );
}

#[test]
fn blankness_is_judged_on_the_decoded_text() {
    for (transfer, plain) in [
        ("base64", "DQo="),
        ("quoted-printable", "=20=0D=0A=C2=A0"),
        ("8bit", "\u{a0}\u{200b}"),
    ] {
        let headers = format!(
            "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {transfer}"
        );
        let alternative = multipart(
            "alternative",
            "b",
            &[
                part(&headers, plain),
                part("Content-Type: text/html", "<p>the words</p>"),
            ],
        );
        let (blocks, truncated) = read(&message(&alternative, ""));
        assert!(!truncated);
        assert_eq!(bodies(&blocks), [("sec:3", "the words")], "{transfer}");
    }
}

#[test]
fn utf_7_and_utf_32_are_flagged() {
    for charset in ["UTF-7", "unicode-1-1-utf-7", "utf-32le"] {
        let headers = format!("Content-Type: text/plain; charset={charset}\r\n");
        let (blocks, truncated) = read(&message(&headers, "caf+AOk-"));
        assert!(truncated, "{charset}");
        assert_eq!(bodies(&blocks), [("sec:1", "caf+AOk-")]);
    }
}

#[test]
fn an_attached_message_spends_only_what_its_parts_decode() {
    let line = "d29yZCB3b3JkIHdvcmQgd29yZCB3b3JkIHdvcmQgd29yZCA=\r\n";
    let large = part(
        "Content-Type: application/pdf; name=big.pdf\r\nContent-Transfer-Encoding: base64",
        &line.repeat(17 * MIB / line.len()),
    );
    let inner = multipart(
        "mixed",
        "i",
        &[
            large,
            part("Content-Type: text/plain", "after the large one"),
        ],
    );
    let forward = part(
        "Content-Type: message/rfc822",
        &format!("Subject: f\r\n{inner}"),
    );
    let mut parts = vec![forward; 5];
    parts.push(part("Content-Type: text/plain", "the last words"));
    let (blocks, truncated) = read(&message(&multipart("mixed", "o", &parts), ""));
    assert!(!truncated);
    let bodies = bodies(&blocks);
    let after = bodies
        .iter()
        .filter(|b| b.1 == "after the large one")
        .count();
    assert_eq!(after, 5);
    assert_eq!(bodies.last(), Some(&("sec:7", "the last words")));
}

#[test]
fn an_attached_message_in_an_unknown_encoding_is_skipped() {
    let headers = "Content-Type: message/rfc822\r\nContent-Transfer-Encoding: x-uuencode\r\n";
    let (blocks, truncated) = read(&message(headers, "Subject: hidden\r\n\r\nwords"));
    assert!(truncated);
    assert_eq!(bodies(&blocks), []);
    assert_eq!(blocks.len(), 2);
}

#[test]
fn a_cut_name_or_parameter_list_is_flagged() {
    let name = format!(
        "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*=utf-8''{}\r\n",
        "x".repeat(2000)
    );
    let parameters = format!("Content-Type: text/plain{}\r\n", "; a=b".repeat(70));
    for headers in [name, parameters] {
        assert!(read(&message(&headers, "body")).1, "{headers}");
    }
}

#[test]
fn a_cut_body_keeps_its_charset() {
    let text = format!("a{}", "\u{e9}".repeat(9 * MIB));
    let (blocks, truncated) = read(&message("Content-Type: text/plain\r\n", &text));
    assert!(truncated);
    let bodies = bodies(&blocks);
    assert!(bodies[0].1.starts_with("a\u{e9}"));
    assert!(bodies.iter().all(|b| !b.1.contains('\u{c3}')));
}

#[test]
fn html_that_never_closes_is_bounded_and_flagged() {
    let html = |body: &str| read(&message("Content-Type: text/html\r\n", body));
    for body in ["a<!-->b", "a<!--->b", "a<!-- x -->b"] {
        let (blocks, truncated) = html(body);
        assert!(!truncated, "{body}");
        assert_eq!(bodies(&blocks), [("sec:1", "ab")], "{body}");
    }
    for body in [
        "a<!-- x>b",
        "a<![CDATA[ x>b",
        "a<!DOCTYPE [ x>b",
        "a<i title=\"x>b",
        "a<i title='x>b",
    ] {
        let (blocks, truncated) = html(body);
        assert!(truncated, "{body}");
        assert_eq!(bodies(&blocks), [("sec:1", "ab")], "{body}");
    }
    for body in ["a<script>b", "a<i b", "a<!x b"] {
        let (blocks, truncated) = html(body);
        assert!(truncated, "{body}");
        assert_eq!(bodies(&blocks), [("sec:1", "a")], "{body}");
    }
    // Many openers with no closer are not searched for one each.
    let started = Instant::now();
    for opener in ["<!-- >", "<![ >"] {
        assert!(html(&opener.repeat(200_000)).1, "{opener}");
    }
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn a_header_line_is_cut_between_characters() {
    let long = format!("Subject: {}\r\n\r\n", "\u{e9}".repeat(40_000));
    let (blocks, truncated) = read(long.as_bytes());
    assert!(truncated);
    assert!(blocks[0].text.chars().all(|c| c == '\u{e9}'));
}

/// A container at the depth ceiling is not opened, so what is in it takes no number.
#[test]
fn a_container_at_the_depth_ceiling_is_not_opened() {
    let mut deep = part("Content-Type: text/plain", "too deep");
    for n in 0..8 {
        deep = multipart("mixed", &format!("b{n}"), &[deep]);
    }
    let outer = multipart(
        "mixed",
        "o",
        &[deep, part("Content-Type: text/plain", "after")],
    );
    let (blocks, truncated) = read(&message(&outer, ""));
    assert!(truncated);
    // The message and seven containers inside it, the last one closed.
    assert_eq!(bodies(&blocks), [("sec:9", "after")]);
}

#[test]
fn what_is_not_a_message_is_malformed() {
    for bytes in [&b""[..], b"just some text\n", b"\x00\x01\x02\x03"] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.eml", bytes);
        let outcome = extractor(&rig).extract(&path, hash);
        assert!(
            matches!(&outcome, ExtractionOutcome::Failed { error, .. } if error == "malformed"),
            "{bytes:?}: {outcome:?}"
        );
    }
    // An mbox's first line is passed over.
    let rig = Rig::new();
    let (path, hash) = rig.write("a.eml", b"From x Fri Dec 25\nSubject: s\n\nb\n");
    assert_eq!(texts(extractor(&rig).extract(&path, hash)), ["s", "b"]);
}
