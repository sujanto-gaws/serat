//! A note says the same with CRLF as with LF (#397; FR-NAV-01, NFR-CMP-01; C-01).

use serat_core::{LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

fn of_kind(text: &str, kind: LinkKind) -> Vec<String> {
    parse(text)
        .links
        .into_iter()
        .filter(|link| link.kind == kind)
        .map(|link| link.target.note)
        .collect()
}

/// A blank line ends the search for `]]`, however lines end and whatever the quote or
/// list puts on it.
#[test]
fn a_wikilink_does_not_cross_a_blank_line() {
    for lines in [
        "[[a\n\nb]]",
        "[[a\n \nb]]",
        "[[a\n\t \nb]]",
        "![[a\n\nb]]",
        "> [[a\n>\n> b]]",
        "> > [[a\n> > \n> > b]]",
        "> > [[a\n>>\n> > b]]",
        "- [[a\n\n  b]]",
        "- > [[a\n  >\n  > b]]",
        "[[a|x\n\ny]]",
    ] {
        for ending in ["\n", "\r\n", "\r"] {
            let text = lines.replace('\n', ending);
            assert!(parse(&text).links.is_empty(), "{text:?}");
        }
    }
}

/// Over one line ending it is still one link, and names the same with every ending.
#[test]
fn a_wikilink_over_one_line_ending_is_read_alike() {
    for (lines, kind) in [
        ("[[a\nb|c\nd]]", LinkKind::Wikilink),
        ("![[a\nb|c\nd]]", LinkKind::Embed),
        ("> [[a\n> b]]", LinkKind::Wikilink),
    ] {
        let lf = parse(lines).links;
        assert_eq!(lf.len(), 1, "{lines:?}");
        assert_eq!(lf[0].kind, kind);
        for ending in ["\r\n", "\r"] {
            let text = lines.replace('\n', ending);
            let other = parse(&text).links;
            assert_eq!(other.len(), 1, "{text:?}");
            assert_eq!(other[0].target, lf[0].target, "{text:?}");
            assert_eq!(other[0].range.end, text.len());
        }
    }
}

/// comrak keeps the CR of a CRLF inside a code span.
#[test]
fn a_code_span_over_lines_reads_alike() {
    for lines in [
        "- [ ] a `b\nc` d\n",
        "- [ ] a `\nb\n` d\n",
        "- [ ] a ` b\n` d\n",
        "- [ ] a `\n \n` d\n",
        "- [ ] a`\nb\n`d\n",
    ] {
        let text = lines.replace('\n', "\r\n");
        assert_eq!(
            parse(&text).tasks[0].text,
            parse(lines).tasks[0].text,
            "{text:?}"
        );
    }
}

/// comrak ends a code span that closes on a later line out by the indentation of
/// another line, which put the start of the next line into the code.
#[test]
fn a_link_after_a_code_span_over_lines_is_read() {
    for lines in [
        "  x\nx ``a\n^``\n[[b]] #t\n",
        "[^1]: x\n\n~~[key:: \n  ``a\n^``\n[[b]] #t\n",
    ] {
        for ending in ["\n", "\r\n"] {
            let text = lines.replace('\n', ending);
            assert_eq!(of_kind(&text, LinkKind::Wikilink), ["b"], "{text:?}");
            assert_eq!(of_kind(&text, LinkKind::Tag), ["t"], "{text:?}");
        }
    }
}
