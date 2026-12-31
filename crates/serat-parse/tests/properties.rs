//! The words of a note's frontmatter, for full-text search (#380; FR-STR-01, US-09;
//! architecture §4.5): every value as written, no key and no comment.

use serat_core::{NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser::new()
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

fn values(yaml: &str) -> String {
    parse(&format!("---\n{yaml}---\nbody\n"))
        .properties
        .map(|p| p.text)
        .unwrap_or_default()
}

#[test]
fn values_are_kept_as_written_without_keys_or_comments() {
    for (yaml, want) in [
        ("due: soon\n", "soon"),
        ("# a remark\ndue: soon # later\n", "soon"),
        ("t: \"a # b\" # c\n", "\"a # b\""),
        ("u: http://x/y#z\n", "http://x/y#z"),
        ("a: [one, \"two # 2\"] # c\n", "[one, \"two # 2\"]"),
        ("tags:\n  - alpha # c\n  - beta\n", "alpha\nbeta"),
        ("tags:\n- alpha\n# c\n- beta\n", "alpha\nbeta"),
        ("empty:\nalso: # only a comment\n", ""),
        // Below a key, everything is part of the value, keys and all.
        ("p:\n  inner: 1 # c\n", "inner: 1"),
        ("m:\n  - k: v\n", "k: v"),
        // A block text keeps its `#` lines; a comment after it is one.
        (
            "b: |\n  one\n\n  # budget\n  two\nnext: n # c\n",
            "one\n# budget\ntwo\nn",
        ),
        ("b: >- # c\n  folded # kept\n# gone\n", "folded # kept"),
        ("k:\n  |\n  text # kept\n", "text # kept"),
        // A quoted value over lines.
        (
            "q: \"first\n  # second\n  third\" # gone\n",
            "\"first\n# second\nthird\"",
        ),
        ("q: \"never closed # kept\n", "\"never closed # kept"),
        ("c: one\n  two # c\n", "one\ntwo"),
        // A flow list over lines: a `#` in a quoted item is its text, wherever the
        // quote opens, and one after the closing quote is a comment.
        ("f: [a,\n  b, \"x # y\"] # c\n", "[a,\nb, \"x # y\"]"),
        (
            "f: [a,\n  'x # y', 'it''s # z'] # c\n",
            "[a,\n'x # y', 'it''s # z']",
        ),
        (
            "f: [\"q \\\" # r\",\n  \"s\" # c\n  , t # c\n]\n",
            "[\"q \\\" # r\",\n\"s\"\n, t\n]",
        ),
        (
            "f: [\"one\n  # two\n  three\", four] # c\n",
            "[\"one\n# two\nthree\", four]",
        ),
        // A quote that is not at an item's start opens nothing.
        ("f: [don't,\n  b # c\n]\n", "[don't,\nb\n]"),
        // A list nobody closed ends at the next key.
        ("f: [a,\nnext: n # c\n", "[a,\nn"),
        // Only digits and signs after `>` or `|` is text, not a header, unless it is one
        // with an indent digit and lines are below it.
        ("n: > 50\n", "> 50"),
        ("when: > 2026-01-01\n", "> 2026-01-01"),
        ("k: >5 # c\n", ">5"),
        ("l:\n- > 7\n- |9 9\n", "> 7\n|9 9"),
        ("b: |2\n  x\nk: >-\n  y\nm: >\nn: 1\n", "x\ny\n1"),
        ("b:\n  >2\n  x\n", "x"),
        // A `#` line in a block text is text: after an indent digit too, and under a
        // `-` with no key, where the text need only be further in than the `-`.
        ("k: >2\n  # budget\n", "# budget"),
        ("l:\n- |\n  # budget\n", "# budget"),
        ("l:\n- |\n  # budget\n  more\n", "# budget\nmore"),
        ("l:\n  - - >2\n      # budget\n", "# budget"),
        ("k: >\n  # budget\n    more\n", "# budget\nmore"),
        ("k: >\n# gone\n  x\n", "x"),
        ("k: > 50\n  # gone\n# gone\n", "> 50"),
        ("k: >5\n# gone\nm: 1\n", ">5\n1"),
        ("l:\n- |\n- two\n", "two"),
        // A key Serat does not accept leaves the line whole.
        ("due date: 2026-01-01\n", "due date: 2026-01-01"),
    ] {
        assert_eq!(values(yaml), want, "{yaml:?}");
    }
}

#[test]
fn the_range_is_the_frontmatter_and_no_body_block_moves() {
    let with = parse("---\r\nstatus: open\r\n---\r\n# H\r\n\r\ntext\r\n");
    let without = parse("# H\r\n\r\ntext\r\n");
    let properties = with.properties.as_ref().expect("values");
    assert_eq!(properties.text, "open");
    assert_eq!(properties.range.start, 0);
    assert!(properties.range.end >= "---\r\nstatus: open\r\n---".len());
    let ords = |note: &ParsedNote| note.blocks.iter().map(|b| b.ord).collect::<Vec<_>>();
    assert_eq!(ords(&with), ords(&without));
    assert!(without.properties.is_none());
    assert!(parse("---\nk:\n---\n").properties.is_none());
}
