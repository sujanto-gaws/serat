//! Where a table's rows are, when comrak's own positions are wrong (#400).

use serat_core::{ByteRange, LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

fn at(text: &str, range: ByteRange) -> &str {
    &text[range.start..range.end]
}

#[test]
fn a_table_under_a_lazy_header_in_a_task_item_is_read_whole() {
    let note = parse("- [x]\n)||\n  -|-\n  \u{1f389}\n ");
    assert_eq!(note.tasks.len(), 1);
    // A field makes the task's text be cut from the table's own range.
    let note = parse("- [x] [k:: v]\n)||\n  -|-\n  \u{1f389} end\n\nafter\n");
    assert!(
        note.tasks[0].text.ends_with("end"),
        "{:?}",
        note.tasks[0].text
    );
}

#[test]
fn a_lone_cr_ends_a_line() {
    for text in ["a\r\r[l](u)\r", "[r]: /u\r\ra [l](u)\r"] {
        let note = parse(text);
        assert_eq!(at(text, note.links[0].range), "[l](u)", "{text:?}");
    }
}

#[test]
fn links_and_code_in_indented_rows_under_a_lazy_header_are_where_they_are() {
    for (header, indent, newline) in [
        ("a|b", "  ", "\n"),
        ("a|b", "  ", "\r\n"),
        ("    a|b", "  ", "\n"),
        ("a|b", "\t", "\n"),
    ] {
        let text = [
            "- item",
            header,
            "  -|-",
            &format!("{indent}[l](u)|`#c` \u{e9}"),
        ]
        .join(newline);
        let note = parse(&text);
        let link = note
            .links
            .iter()
            .find(|link| link.kind == LinkKind::Markdown)
            .expect("link");
        assert_eq!(at(&text, link.range), "[l](u)", "{text:?}");
        assert!(
            note.links.iter().all(|link| link.kind != LinkKind::Tag),
            "a tag read out of a code span: {text:?}"
        );
    }
}

#[test]
fn a_quoted_table_keeps_a_cell_that_starts_with_an_angle_bracket() {
    let text = "> a|b\n> -|-\n>    [l](u)|>\u{e9}\n";
    let note = parse(text);
    assert_eq!(at(text, note.links[0].range), "[l](u)");
}
