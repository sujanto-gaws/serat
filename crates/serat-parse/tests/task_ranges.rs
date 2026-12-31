//! A task's checkbox range and text, and positions on tab-indented lines (#401;
//! FR-STR-12, FR-VIW-04, NFR-CMP-01; ADR-0008, ADR-0021).

use serat_core::{LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

/// comrak places the box as if the definitions above it were not there.
#[test]
fn a_box_under_reference_definitions_is_where_it_is_stored() {
    for (lines, before_box) in [
        ("* [a]:/u\n[/]\n", "* [a]:/u\n["),
        ("-\t[a]:/u\n[/]\n", "-\t[a]:/u\n["),
        (
            "- [a]: /u\n  [b]: /v\n  [x] buy\n",
            "- [a]: /u\n  [b]: /v\n  [",
        ),
    ] {
        for (text, before_box) in [
            (lines.to_owned(), before_box.to_owned()),
            (
                lines.replace('\n', "\r\n"),
                before_box.replace('\n', "\r\n"),
            ),
        ] {
            let note = parse(&text);
            let at = note.tasks[0].marker_range.map(|range| range.start);
            assert_eq!(at, Some(before_box.len()), "{text:?}");
        }
    }
}

#[test]
fn a_box_that_cannot_be_found_has_no_range() {
    let note = parse("10) \n-\t[^1]: \n     [r]: /u\n[ ] :~~\n");
    assert_eq!(note.tasks.len(), 1);
    assert_eq!(note.tasks[0].marker_range, None);
}

/// The text of a task with a field in it is what follows its box, less the field.
#[test]
fn a_task_under_a_definition_keeps_its_whole_text() {
    for text in [
        "- [a]: /u\n[x] buy (k:: v)\n",
        "- [a]: /a/long/address/of/some/page\n[x] buy (k:: v)\n",
    ] {
        assert_eq!(parse(text).tasks[0].text, "buy", "{text:?}");
    }
}

/// The bytes of each Markdown link and tag.
fn written(text: &str) -> Vec<&str> {
    parse(text)
        .links
        .iter()
        .filter(|link| matches!(link.kind, LinkKind::Markdown | LinkKind::Tag))
        .map(|link| &text[link.range.start..link.range.end])
        .collect()
}

/// A continuation line that leaves out its container's marker or indentation, with a
/// tab: comrak puts what is on it up to three bytes to the right.
#[test]
fn what_is_on_a_lazy_line_with_a_tab_is_where_it_is_read() {
    for (lines, expected) in [
        ("- >a\n\t[l](u)\n", vec!["[l](u)"]),
        (">>a\n>\t[l](u) #t\n", vec!["[l](u)", "#t"]),
        (">>a\n>\t`c` #t\n", vec!["#t"]),
        ("- >a\n\t\\* [l](u)\n", vec!["[l](u)"]),
        // The line break before it goes with a reference definition.
        ("- >[r]: /u\n\t[l](u)\n", vec!["[l](u)"]),
    ] {
        for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
            let mut read = written(&text);
            read.sort_unstable_by_key(|piece| piece.starts_with('#'));
            assert_eq!(read, expected, "{text:?}");
        }
    }
}

/// comrak ends an HTML block after a tab past its line, into the next one.
#[test]
fn an_html_block_on_a_tab_indented_line_ends_on_its_own_line() {
    let lines = "- <div>-->`#c`\n\t\t[[x]]\n[[a|b\n> b]]\n";
    for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
        let links = parse(&text).links;
        assert!(links.iter().any(|link| link.target.note == "a"), "{text:?}");
    }
    let lines = "- [ ] a\n\t<div>x\n\n";
    let lf = parse(lines).tasks[0].range;
    let crlf = parse(&lines.replace('\n', "\r\n")).tasks[0].range;
    assert_eq!((crlf.start, crlf.end), (lf.start, lf.end + 1));
}

/// The block that comrak ends out took the line after it, outside the quote, with it.
#[test]
fn a_link_after_an_html_block_on_a_tab_indented_line_is_read() {
    for text in [">\t<div> \n[[d]] \n", ">\t<!--  \ta \n[[d]] </div>\n\n"] {
        for text in [text.to_owned(), text.replace('\n', "\r\n")] {
            assert_eq!(parse(&text).links.len(), 1, "{text:?}");
        }
    }
}

/// These were recorded as links lost to a wrong position. They are indented code
/// blocks, to comrak and to cmark-gfm.
#[test]
fn a_tab_after_two_list_markers_starts_a_code_block() {
    for text in ["- - \t![[p.png]] `v`\n", "[^1]: - \t![[p.png]] `v`\n"] {
        assert!(parse(text).links.is_empty(), "{text:?}");
    }
}

/// A code span that runs on to a less indented line leaves the tag behind it.
#[test]
fn a_tag_after_a_code_span_that_ends_on_a_less_indented_line_is_read() {
    let mut read = written("- x\n  a `b\nc` #t [l](u)\n");
    read.sort_unstable();
    assert_eq!(read, ["#t", "[l](u)"]);
}

/// comrak does not count a lone CR in the frontmatter as a line, so a task had the box
/// of the one above it.
#[test]
fn a_lone_cr_in_the_frontmatter_shifts_no_position() {
    for text in [
        "---\nq: 1\rz: 1\n---\n- [ ] one\n- [ ] two\n- [ ] three\n",
        "---\r\nq: 1\r\rz: 1\r\n---\r\n\r\n- [ ] one\r\n- [ ] two\r\n- [ ] three\r\n",
    ] {
        let note = parse(text);
        for task in &note.tasks {
            let box_of = text.find(&format!("] {}", task.text)).map(|end| end - 1);
            assert_eq!(task.marker_range.map(|at| at.start), box_of, "{text:?}");
        }
        assert_eq!(note.tasks.len(), 3, "{text:?}");
    }
}

/// The line after a multi-line code span has no line break of its own before its text,
/// so what starts later on it is not taken for a lazy line's text and moved left.
#[test]
fn what_follows_a_code_span_on_its_last_line_is_not_moved() {
    for text in ["- a `x\n\ty`[l](u)\n", "> a `x\n>\ty`[l](u)\n"] {
        assert_eq!(written(text), ["[l](u)"], "{text:?}");
    }
}

/// The last line of a code span or comment has no line break of its own before its
/// text, and comrak puts what follows the span there to the right as on any lazy line.
#[test]
fn what_follows_a_span_that_runs_onto_a_tab_line_is_where_it_is_read() {
    for lines in [
        ">>a `x\n>\ty`[l](u)\n",
        ">>a ``x\n>\ty` z``[l](u)\n",
        ">>a <!--\n>\ty -->[l](u)\n",
        ">>a `x\n>\ty`\\* [l](u)\n",
        "- a `x\n\ty`[l](u)\n",
    ] {
        for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
            assert_eq!(written(&text), ["[l](u)"], "{text:?}");
        }
    }
}

/// What a range that is out changes of what is stored.
#[test]
fn a_link_behind_such_a_span_hides_no_field_and_has_its_block() {
    let note = parse(">>a `x\n>\ty`[l](u)[k:: v]\n");
    let keys: Vec<&str> = note.fields.iter().map(|field| field.key.as_str()).collect();
    assert_eq!(keys, ["k"]);
    // A link's label is no field of the task.
    let note = parse("1. - [ ] a `x\n\ty` [due:: 2026-01-02](u) b\n");
    assert!(note.fields.is_empty(), "{:?}", note.fields);
    let note = parse(">>a `x\n>\ty`[l](u)\n");
    assert!(note.links[0].block_ord.is_some());
    let note = parse("1. - a `x\n\ty`[l](u)\n   - b\n");
    let held = note.links[0].block_ord.expect("a block");
    assert!(
        note.blocks[held as usize].text.starts_with('a'),
        "{:?}",
        note.blocks
    );
}

/// A code span that is the last thing inside emphasis, bold, strikethrough or a label
/// has no next sibling; what follows on its tab line is placed all the same.
#[test]
fn what_follows_a_wrapped_span_on_a_tab_line_is_where_it_is_written() {
    for (open, close) in [("*", "*"), ("**", "**"), ("~~", "~~"), ("[", "](w)")] {
        for (text, link) in [
            (
                format!("1. - [ ] a {open}`x\n\ty`{close} [due:: 2026-01-02](u) b\n"),
                "[due:: 2026-01-02](u)",
            ),
            (
                format!(">>a {open}`x\n>\ty`{close}[l](u)[k:: v]\n"),
                "[l](u)",
            ),
        ] {
            let note = parse(&text);
            assert!(
                written(&text).contains(&link),
                "{text:?}: {:?}",
                written(&text)
            );
            if let Some(field) = note.fields.first() {
                assert!(
                    ["v", "2026-01-02"]
                        .contains(&&text[field.value_range.start..field.value_range.end]),
                    "{text:?}"
                );
            }
        }
    }
}
