//! Tab-indented lines, where comrak 0.54 puts inline nodes to the right of where they
//! are (#397; FR-NAV-01, FR-STR-04, NFR-CMP-01).

use comrak::{Options, markdown_to_html};
use serat_core::{LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

fn written(text: &str) -> Vec<&str> {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
        .links
        .iter()
        .filter(|link| link.kind != LinkKind::Markdown)
        .map(|link| &text[link.range.start..link.range.end])
        .collect()
}

#[test]
fn what_is_between_two_code_spans_on_a_tab_indented_line_is_read() {
    for (text, expected) in [
        ("- item\n\t- a\n\tb `c` and [[d]] `e`\n", "[[d]]"),
        ("- item\n\t- a\n\tb `c` and #d `e`\n", "#d"),
        ("- item\n\t> a\n\tb `c` and [[d]] `e`\n", "[[d]]"),
        ("> - a\n>\tb `c` and [[d]] `e`\n", "[[d]]"),
        ("- item\n\t- a\n\tb ``c`` and [[d]] ``e``\n", "[[d]]"),
    ] {
        for text in [text.to_owned(), text.replace('\n', "\r\n")] {
            assert_eq!(written(&text), [expected], "{text:?}");
        }
    }
}

/// The links read are the ones comrak's own HTML has outside code, however the lines
/// are indented. Notes in which comrak has a code block are left out, so about 22,000
/// of the 40,000 are compared.
#[test]
fn random_tab_indented_notes_lose_no_link_after_a_code_span() {
    const PREFIXES: [&str; 12] = [
        "", "- ", "\t", "\t\t", "  ", "> ", ">", "\t- ", "1. ", "\t> ", "  \t", "- - ",
    ];
    const PIECES: [&str; 8] = ["a ", "`c` ", "``e`` ", "[[d]] ", "[[d]] ", " ", "\t", "b "];
    let mut state = 0x5e7a_7000_0000_0397_u64;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    for number in 0..40_000 {
        let mut text = String::new();
        for _ in 0..1 + next(5) {
            for _ in 0..next(3) {
                text.push_str(PREFIXES[next(PREFIXES.len())]);
            }
            for _ in 0..next(6) {
                text.push_str(PIECES[next(PIECES.len())]);
            }
            text.push('\n');
        }
        let html = markdown_to_html(&text, &Options::default());
        // Where a code block is in question, not held: comrak misplaces those after a
        // tab too, and this is about code spans.
        if html.contains("<pre>") {
            continue;
        }
        // Every other part, from the first, is outside `<code>`.
        let outside: usize = html
            .split("<code>")
            .enumerate()
            .map(|(at, part)| {
                let part = match at {
                    0 => part,
                    _ => part.split_once("</code>").map_or("", |(_, rest)| rest),
                };
                part.matches("[[d]]").count()
            })
            .sum();
        assert_eq!(written(&text).len(), outside, "note {number}: {text:?}");
    }
}
