//! Where things are when comrak's own positions are wrong, mostly in tables (#400).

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

#[test]
fn links_in_a_lazy_header_row_and_in_the_rows_under_it_are_where_they_are() {
    let text = "- item\na|[l](u)\n  -|-\n  b|[l](u)";
    let note = parse(text);
    assert_eq!(note.links.len(), 2);
    for link in &note.links {
        assert_eq!(at(text, link.range), "[l](u)");
    }
    assert_ne!(note.links[0].range, note.links[1].range);
}

#[test]
fn a_definition_ended_by_a_lone_cr_defines_and_the_links_after_it_are_where_they_are() {
    let text = "[r]: /u\ra [l](u)\rb [r]\r";
    let note = parse(text);
    let found: Vec<&str> = note.links.iter().map(|link| at(text, link.range)).collect();
    assert_eq!(found, ["[l](u)", "[r]"]);
}

#[test]
fn a_misplaced_task_marker_does_not_cut_a_character() {
    // comrak puts the marker on the `a` of the definition; the byte after it is inside
    // the accented letter, and the field makes the task's text be sliced from there.
    let note = parse("- [a\u{e9}]:/u\n[x]\nk:: v");
    assert_eq!(note.tasks.len(), 1);
}

#[test]
fn a_lone_cr_ends_an_inline_fields_line() {
    for (text, value) in [("k:: v\rnext line\rlast", "v"), ("a\rk:: v\rnext", "v")] {
        let note = parse(text);
        assert_eq!(note.fields.len(), 1, "{text:?}");
        assert_eq!(at(text, note.fields[0].value_range), value, "{text:?}");
    }
}
