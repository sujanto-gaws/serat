//! The first line that is exactly `---` closes the properties, whatever its line end
//! (#426; FR-NAV-01, FR-NAV-02, FR-STR-04, NFR-REL-01; ADR-0003, ADR-0008).
//!
//! comrak 0.54 takes a later line that ends in CRLF before an earlier one that ends
//! in LF, and everything down to it was then no part of the note.

use serat_core::{LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

#[test]
fn what_is_above_a_later_crlf_rule_is_indexed() {
    let note = parse("---\na: 1\n---\n\n# H\n\n[[x]]\n\n---\r\nmore\n");
    let texts: Vec<&str> = note
        .blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(texts, ["H", "[[x]]", "", "more"]);
    let links: Vec<&str> = note
        .links
        .iter()
        .map(|link| link.target.note.as_str())
        .collect();
    assert_eq!(links, ["x"]);
    assert_eq!(note.fields.len(), 1);
}

/// Every range is where it is in the file.
#[test]
fn ranges_are_exact_after_the_earlier_closing_line() {
    for head in [
        "---\na: 1\n---\n",
        "\u{feff}---\r\ntitle: \"[[t]]\"\n---\n",
        "---\nq: 1\rz: 1\n---\n",
    ] {
        let body = "\n- [ ] do [l](u) #t\n\n| a |\n|---|\n| [[c]] |\n\n[r]: /u\nk:: v\n\n---\r\nmore [[m]]\n";
        let text = format!("{head}{body}");
        let note = parse(&text);
        let mut read = 0;
        for link in &note.links {
            let written = &text[link.range.start..link.range.end];
            let expected = match link.kind {
                LinkKind::Markdown => "[l](u)".to_owned(),
                LinkKind::Tag => "#t".to_owned(),
                _ => format!("[[{}]]", link.target.note),
            };
            assert_eq!(written, expected, "{text:?}");
            read += 1;
        }
        assert!(read >= 4, "{text:?}");
        assert!(note.links.iter().any(|link| link.target.note == "m"));
        let at = note.tasks[0].marker_range.expect("a box");
        assert_eq!(at.start, text.find("[ ]").expect("box") + 1);
        let field = note
            .fields
            .iter()
            .find(|field| field.key == "k")
            .expect("k");
        assert_eq!(&text[field.range.start..field.range.end], "k:: v");
    }
}

/// An empty block and a line with more than `---` close nothing, as before.
#[test]
fn what_does_not_close_a_block_still_does_not() {
    for text in [
        "---\n---\n[[x]]\n",
        "---\na: 1\n--- \n[[x]]\n",
        "---\na: 1\n----\n[[x]]\n",
    ] {
        assert!(parse(text).fields.is_empty(), "{text:?}");
    }
}
