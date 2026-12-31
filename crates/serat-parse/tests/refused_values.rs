//! Frontmatter values the parser refuses or reads only in part (task #379; FR-STR-01,
//! FR-STR-03, US-09). `fields`, the title and the type are pinned beside the report:
//! adding the report does not change them.

use std::time::{Duration, Instant};

use serat_core::{
    FieldSource, FieldValue, NoteParser, ParsedNote, RefusalReason, RefusedKey, VaultPath,
};
use serat_parse::CommonMarkParser;

use RefusalReason::{BlockText, Continued, Nested, Quote, Syntax, UnquotedLink};

fn parse(yaml: &str) -> ParsedNote {
    let text = format!("---\n{yaml}---\nbody\n");
    CommonMarkParser::new()
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

type Report = (String, RefusalReason, bool, Vec<(RefusalReason, u32)>);

fn report(yaml: &str) -> Vec<Report> {
    parse(yaml)
        .refused
        .into_iter()
        .map(|r| (r.key, r.reason, r.stored, r.items))
        .collect()
}

/// The literals stored for `key`; `None` if it has no frontmatter field.
fn stored(yaml: &str, key: &str) -> Option<Vec<String>> {
    parse(yaml)
        .fields
        .into_iter()
        .find(|f| f.key == key && f.source == FieldSource::Frontmatter)
        .map(|f| f.literals)
}

fn continued_quoted(yaml: &str) -> u32 {
    parse(yaml).refused.iter().map(|r| r.continued_quoted).sum()
}

/// `yaml` refuses the whole value of `k`, giving no field.
fn lost(yaml: &str, reason: RefusalReason) {
    assert_eq!(
        report(yaml),
        [("k".to_owned(), reason, false, vec![])],
        "{yaml:?}"
    );
    assert_eq!(stored(yaml, "k"), None, "{yaml:?}");
}

/// `yaml` reads `k` in part, as `literal`.
fn part(yaml: &str, reason: RefusalReason, literal: &str) {
    assert_eq!(
        report(yaml),
        [("k".to_owned(), reason, true, vec![])],
        "{yaml:?}"
    );
    assert_eq!(
        stored(yaml, "k"),
        Some(vec![literal.to_owned()]),
        "{yaml:?}"
    );
}

/// `yaml` loses the list `k` to these items.
fn list(yaml: &str, items: &[(RefusalReason, u32)]) {
    assert_eq!(
        report(yaml),
        [("k".to_owned(), items[0].0, false, items.to_vec())],
        "{yaml:?}"
    );
    assert_eq!(stored(yaml, "k"), None, "{yaml:?}");
}

#[test]
fn a_map_below_a_key_is_nested() {
    lost("k:\n  a: 1\n", Nested);
    lost("k:\n  a:\n    b: 1\n", Nested);
    lost("k:\n  \"a b\": 1\n", Nested);
    lost("k:\n  {a: 1}\n", Nested);
}

#[test]
fn a_list_is_lost_to_each_kind_of_item_and_its_other_items_with_it() {
    list("k:\n  - ok\n  - name: x\n    type: y\n", &[(Nested, 1)]);
    list("k:\n  - - a\n  - ok\n", &[(Nested, 1)]);
    list("k:\n  - [a]\n", &[(Nested, 1)]);
    list("k:\n  - {a: 1}\n", &[(Nested, 1)]);
    list("k:\n  -\n    name: x\n", &[(Nested, 1)]);
    list("k:\n  - \"a\": 1\n", &[(Nested, 1)]);
    list("k:\n  - ok\n  - [[Some Note]]\n", &[(UnquotedLink, 1)]);
    list("k:\n  - \"open\n  - ok\n", &[(Quote, 1)]);
    list("k:\n  - \"open\n    on\n", &[(Quote, 1)]);
    // A line starting `#` inside a quote is its text.
    list("k:\n  - \"open\n    # a\"\n  - ok\n", &[(Continued, 1)]);
    list("k:\n  -\n    \"open\n", &[(Quote, 1)]);
    list("k:\n  - \"open\n", &[(Quote, 1)]);
    list("k:\n  - \"a\" b\n", &[(Quote, 1)]);
    list("k:\n  - 'a'b\n", &[(Quote, 1)]);
    list("k:\n  - |\n    text\n", &[(BlockText, 1)]);
    list("k:\n  - &x a\n  - *x\n  - !!str a\n", &[(Syntax, 3)]);
    list("k:\n  - first\n    second\n", &[(Continued, 1)]);
    list("k:\n  - \"first\n    second\"\n  - ok\n", &[(Continued, 1)]);
    list("k:\n  -\n    later\n", &[(Continued, 1)]);
    list(
        "k:\n  - [[a]]\n  - [[b]]\n  - x: 1\n  - fine\n",
        &[(UnquotedLink, 2), (Nested, 1)],
    );
}

#[test]
fn uneven_indentation_is_nested() {
    list("k:\n  - a\n - b\n", &[(Nested, 1)]);
    list("k:\n  - a\n    - b\n", &[(Nested, 1)]);
    list("k:\n  - a\n  b: 1\n", &[(Nested, 1)]);
    // Any depth, the same for all items, is a list.
    assert_eq!(report("k:\n- a\n- b\n"), []);
    assert_eq!(report("k:\n      - a\n      - b\n"), []);
}

#[test]
fn a_block_text_is_reported_and_still_stored_as_its_header() {
    for header in ["|", ">", "|-", ">+", "|2"] {
        part(&format!("k: {header}\n  one\n  two\n"), BlockText, header);
    }
    part("k: |\n", BlockText, "|");
    part("k: | # note\n  one\n", BlockText, "|");
    // The header on the next line.
    lost("k:\n  |\n  one\n", BlockText);
    part("k: > 5\n", Syntax, "> 5");
}

#[test]
fn a_plain_value_that_continues_keeps_its_first_line_only() {
    part("k: first\n  second\n", Continued, "first");
    part("k: first\n\n  second\n", Continued, "first");
    part("k: first\n# c\n  second\n", Continued, "first");
    part("k: [[A]]\n  more\n", Continued, "[[A]]");
    part("k: 2026-01-01\n\t and more\n", Continued, "2026-01-01");
    part("k: first\n  - second\n", Continued, "first");
    assert_eq!(continued_quoted("k: first\n  second\n"), 0);
    // Starting on the next line, it gives nothing at all.
    lost("k:\n  first\n  second\n", Continued);
    lost("k:\n  only\n", Continued);
    // A flow list left open, with or without more lines.
    part("k: [a, b\n", Continued, "[a, b");
    part("k: [a,\n  b]\n", Continued, "[a,");
}

#[test]
fn a_quoted_value_that_continues_is_cut_with_its_opening_quote() {
    part("k: \"first\n  second\"\n", Continued, "\"first");
    part("k: 'first\n  second'\n", Continued, "'first");
    lost("k:\n  \"first\n  second\"\n", Continued);
    lost("k:\n  \"all on the next line\"\n", Continued);
    for yaml in [
        "k: \"first\n  second\"\n",
        "k:\n  \"first\n  second\"\n",
        "k:\n  - \"first\n    second\"\n",
    ] {
        assert_eq!(continued_quoted(yaml), 1, "{yaml:?}");
    }
}

#[test]
fn quotes_that_never_close_or_are_followed_by_text() {
    part("k: \"abc\n", Quote, "\"abc");
    // Never closed, with lines below: `quote`, not `continued`.
    part("k: \"abc\n  def\n", Quote, "\"abc");
    part("k: 'abc\n  it''s\n", Quote, "'abc");
    lost("k:\n  \"abc\n", Quote);
    lost("k:\n  \"abc\n  def\n", Quote);
    assert_eq!(continued_quoted("k: \"abc\n  def\n"), 0);
    part("k: \"a\" b\n", Quote, "\"a\" b");
    part("k: \"yes\" and \"no\"\n", Quote, "\"yes\" and \"no\"");
    part("k: 'a' 'b'\n", Quote, "'a' 'b'");
    part("k: \"a\"\n  more\n", Quote, "a");
    assert_eq!(report("k: \"a # b\" # c\n"), []);
    assert_eq!(report("k: 'it''s'\n"), []);
}

#[test]
fn anchors_tags_and_reserved_characters_are_syntax() {
    // On the key's line these are read as the text written, and refused nowhere.
    for value in ["{a: b}", "{a: 1", "&x one", "*x", "!t one", "!!str x"] {
        let yaml = format!("k: {value}\n");
        assert_eq!(report(&yaml), [], "{value}");
        assert_eq!(stored(&yaml, "k"), Some(vec![value.to_owned()]), "{value}");
    }
    for value in ["%x", "@x", "`x`", "- a", "? a", "-"] {
        part(&format!("k: {value}\n"), Syntax, value);
    }
    lost("k:\n  [a, b]\n", Continued);
    lost("k:\n  [[A]]\n", Continued);
    lost("k:\n  &x\n", Syntax);
    lost("k:\n  &x one\n", Syntax);
    list("k:\n  -\n    [[A]]\n", &[(Continued, 1)]);
    // Plain text that only begins with these characters' neighbours.
    for value in ["-1", "?x", "a & b", "C# notes", "x: y", "(a)", "a|b"] {
        assert_eq!(report(&format!("k: {value}\n")), [], "{value}");
    }
}

#[test]
fn a_flow_list_reports_the_items_it_does_not_read_as_written() {
    let flow = |yaml: &str, items: &[(RefusalReason, u32)]| {
        assert_eq!(
            report(yaml),
            [("k".to_owned(), items[0].0, true, items.to_vec())],
            "{yaml:?}"
        );
        assert!(stored(yaml, "k").is_some(), "{yaml:?}");
    };
    flow("k: [a, [[B]]]\n", &[(UnquotedLink, 1)]);
    flow("k: [a, [b]]\n", &[(Nested, 1)]);
    flow("k: [{a: 1}]\n", &[(Nested, 1)]);
    flow("k: [a: 1]\n", &[(Nested, 1)]);
    flow("k: [\"a\" b, c]\n", &[(Quote, 1)]);
    flow("k: [&a x, *a, -]\n", &[(Syntax, 2), (Nested, 1)]);
    // A list of links written as a value is one text.
    part("k: [[[A]], [[B]]]\n", UnquotedLink, "[[[A]], [[B]]]");
    part("k: [[a], b]\n", Nested, "[[a], b]");
    for fine in [
        "k: []\n",
        "k: [a, b]\n",
        "k: [2026-01-01, -3]\n",
        "k: [\"[[A]]\", 'b: c']\n",
        "k: [a, b] # [c]\n",
        "k: [[A]]\n",
        "k: [[A]], [[B]]\n",
    ] {
        assert_eq!(report(fine), [], "{fine}");
    }
}

#[test]
fn a_null_is_not_a_refusal() {
    for yaml in [
        "k:\n",
        "k: ~\n",
        "k: null\n",
        "k: # c\n",
        "k:\n  # c\n\nother: 1\n",
        "k:\n  -\n  - # c\n",
        "tags: #project\n",
    ] {
        assert_eq!(report(yaml), [], "{yaml:?}");
    }
}

#[test]
fn a_key_with_a_space_a_dot_or_quotes_gives_no_field_and_is_told_apart() {
    for (yaml, name, form) in [
        ("due date: 2026-01-01\n", "due date", RefusedKey::Space),
        ("a.b: 1\n", "a.b", RefusedKey::Dot),
        ("\"due\": 1\n", "due", RefusedKey::Quoted),
        ("'due' : 1\n", "due", RefusedKey::Quoted),
        ("due date:\n", "due date", RefusedKey::Space),
        ("a.b:\r\n  - x\r\n", "a.b", RefusedKey::Dot),
    ] {
        let note = parse(yaml);
        assert!(note.fields.is_empty(), "{yaml:?}");
        assert_eq!(note.refused.len(), 1, "{yaml:?}");
        let found = &note.refused[0];
        assert_eq!(
            (
                found.key.as_str(),
                found.reason,
                found.stored,
                found.bad_key
            ),
            (name, Syntax, false, Some(form)),
            "{yaml:?}"
        );
    }
    // Not a `key:` line at all.
    for yaml in ["just text.\n", "# a.b: c\n", "- a.b: c\n"] {
        assert_eq!(report(yaml), [], "{yaml:?}");
    }
}

#[test]
fn a_key_with_any_other_character_is_counted_and_text_with_a_colon_is_not() {
    for name in ["a/b", "a(b)", "a&b", "a+b", "50%", "<<", "a/b:c", "(x)"] {
        for yaml in [format!("{name}: 1\n"), format!("{name}:\r\n  - x\r\n")] {
            let note = parse(&yaml);
            assert_eq!(note.refused.len(), 1, "{yaml:?}");
            assert_eq!(
                (note.refused[0].key.as_str(), note.refused[0].bad_key),
                (name, Some(RefusedKey::Other)),
                "{yaml:?}"
            );
        }
    }
    for yaml in [
        // URLs and other colons with no space after them.
        "k: https://example.com/a: b\n",
        "k:\n  - https://example.com\n",
        "a/b:1\n",
        // Colons inside a value, on its line or below it.
        "k: see (a/b): then\n",
        "k: \"x (y): z\"\n",
        "k: [a, \"(b): c\"]\n",
        // Flow syntax and a comment.
        "{a/b: 1}\n",
        "]: x\n",
        "# a/b: c\n",
        ": x\n",
    ] {
        assert!(
            parse(yaml).refused.iter().all(|r| r.bad_key.is_none()),
            "{yaml:?}"
        );
    }
    // Below a value the line is that value's, and is not counted as a key.
    for yaml in [
        "k: |\n  see (a/b): then\n",
        "k: one\n  see (a/b): then\n",
        "k: \"one\n  see (a/b): then\"\n",
        "k:\n  see (a/b): then\n",
    ] {
        assert!(
            parse(yaml).refused.iter().all(|r| r.bad_key.is_none()),
            "{yaml:?}"
        );
    }
}

#[test]
fn a_line_with_no_space_after_the_first_colon_is_marked_and_still_read() {
    for (yaml, key, literal) in [
        ("due:2026-01-01\n", "due", "2026-01-01"),
        ("a:b/c: 1\r\n", "a", "b/c: 1"),
        ("https://example.com\n", "https", "//example.com"),
        ("k:\"x\n", "k", "\"x"),
    ] {
        let note = parse(yaml);
        assert_eq!(note.refused.len(), 1, "{yaml:?}");
        let found = &note.refused[0];
        assert_eq!(
            (
                found.key.as_str(),
                found.reason,
                found.stored,
                found.bad_key
            ),
            (key, Syntax, true, Some(RefusedKey::NoSpace)),
            "{yaml:?}"
        );
        assert_eq!(
            stored(yaml, key),
            Some(vec![literal.to_owned()]),
            "{yaml:?}"
        );
    }
    // Type and title are read as before.
    let note = parse("type:meeting\ntitle:T\n");
    assert_eq!(note.note_type.as_deref(), Some("meeting"));
    assert_eq!(note.title.as_deref(), Some("T"));
    assert_eq!(note.refused.len(), 2);
    // Lines below belong to it, and are not counted a second time.
    let note = parse("k:one\n  j:two\n");
    assert_eq!((note.refused.len(), note.refused[0].false_keys), (1, 1));
    // A space, a tab or the end of the line is enough.
    for fine in ["k: v\n", "k:\tv\n", "k:\r\n", "k : v:w\n", "k:\n  - a:b\n"] {
        assert_eq!(report(fine), [], "{fine:?}");
    }
}

#[test]
fn a_key_with_no_space_above_a_list_is_marked_too() {
    for yaml in ["k:#c\n  - a\n", "k:#c\n- a\n"] {
        let note = parse(yaml);
        assert_eq!(note.refused.len(), 1, "{yaml:?}");
        assert_eq!(note.refused[0].bad_key, Some(RefusedKey::NoSpace));
        assert_eq!(stored(yaml, "k"), Some(vec!["a".to_owned()]));
    }
    // No field is read, so there is none to lose.
    assert_eq!(report("k:#c\n"), []);
    assert_eq!(report("k: #c\n  - a\n"), []);
}

/// Today's behaviour, confirmed here and reported, not fixed: a line below a value is
/// read as a key of its own. **#379 turns these round** in `INDEX_VERSION` 20, when
/// the fields and the type below must all be absent.
#[test]
fn lines_below_a_value_still_make_fields_and_set_the_type_today() {
    let counts = |yaml: &str| {
        let note = parse(yaml);
        assert_eq!(note.refused.len(), 1, "{yaml:?}: {:?}", note.refused);
        (note.refused[0].false_keys, note.refused[0].false_types)
    };

    let block_text = "desc: |\n  type: project\n";
    assert_eq!(parse(block_text).note_type.as_deref(), Some("project"));
    assert_eq!(stored(block_text, "type"), Some(vec!["project".to_owned()]));
    assert_eq!(counts(block_text), (1, 1));

    let continued = "note: one\n  status: done\n";
    assert_eq!(stored(continued, "status"), Some(vec!["done".to_owned()]));
    assert_eq!(counts(continued), (1, 0));

    // A list below the value, a bad key, and a line that would itself be refused.
    assert_eq!(counts("d: |\n  k:\n    - a\n  j: [x\n"), (2, 0));
    assert_eq!(counts("due date: |\n  type: t\n"), (1, 1));
    assert_eq!(counts("d: \"a\n  b c: \"y\n  d\"\n"), (0, 0));

    // A key after the value is the author's own.
    assert_eq!(parse("k: |\n  a\nj: %x\n").refused.len(), 2);
    assert_eq!(counts("k: |\n  a\nj: 1\n"), (0, 0));

    // A map read as nothing makes no field.
    assert_eq!(counts("m:\n  type: t\n"), (0, 0));
    assert_eq!(parse("m:\n  type: t\n").note_type, None);
}

#[test]
fn crlf_and_tabs_are_read_alike() {
    part("k: first\r\n  second\r\n", Continued, "first");
    part("k: |\r\n  a\r\n", BlockText, "|");
    lost("k:\r\n\ta: 1\r\n", Nested);
    list("k:\r\n\t- ok\r\n\t- [[A]]\r\n", &[(UnquotedLink, 1)]);
    assert_eq!(report("k:\r\n  - a\r\n  - b\r\nj: x\r\n"), []);
}

/// Every row here is what the parser stored before the report existed (555cfb8).
#[test]
fn fields_title_and_type_are_as_before_the_report() {
    let note = parse(concat!(
        "a: |\n  x\n",
        "b: \"y\n  z\"\n",
        "c: one\n  two\n",
        "d: [p, [q]]\n",
        "e:\n  f: 1\n",
        "g:\n  - [[h]]\n",
        "due date: 1\n",
        "\"i\": 2\n",
        "title: !x\n",
        "type: *t\n",
        "j: {k: 1}\n",
    ));
    assert_eq!(note.note_type.as_deref(), Some("*t"));
    assert_eq!(note.title.as_deref(), Some("!x"));
    let fields: Vec<(&str, Vec<&str>)> = note
        .fields
        .iter()
        .map(|f| {
            (
                f.key.as_str(),
                f.literals.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("a", vec!["|"]),
            ("b", vec!["\"y"]),
            ("c", vec!["one"]),
            ("d", vec!["p", "[q]"]),
            ("title", vec!["!x"]),
            ("type", vec!["*t"]),
            ("j", vec!["{k: 1}"]),
        ]
    );
    assert_eq!(note.fields[0].value, FieldValue::Text("|".to_owned()));
    assert_eq!(note.refused.len(), 8);
}

#[test]
fn a_type_notes_fields_list_is_not_refused() {
    let yaml = "type: type\nname: p\nfields:\n  - name: a\n    type: date\nbad:\n  x: 1\n";
    assert_eq!(report(yaml), [("bad".to_owned(), Nested, false, vec![])]);
    // In any other note the same list is a list of maps.
    let other = "fields:\n  - name: a\n    type: date\n";
    assert_eq!(report(other).len(), 1);
}

/// Linear in the size of the frontmatter: each of these would take minutes if a line
/// were looked at once for every line before it (NFR-PRF-04).
#[test]
fn very_large_and_very_deep_frontmatter_is_linear() {
    let n = 100_000;
    let deep: String = (0..3_000)
        .map(|i| format!("{}k{i}:\n", " ".repeat(i)))
        .collect();
    let cases = [
        format!("k:\n{}", "  a: 1\n".repeat(n)),
        format!("k:\n{}", "  - [[x]]\n".repeat(n)),
        format!("k: |\n{}", "  a: \"b\n".repeat(n)),
        "k: a\n  b\n".repeat(n),
        "a b: |\n  c d: 1\n".repeat(n),
        format!("k: [{}]\n", "[[x]], ".repeat(n)),
        format!("k: a\n{}  b\n", "\n# c\n".repeat(n)),
        deep,
    ];
    for yaml in cases {
        let started = Instant::now();
        let note = parse(&yaml);
        assert!(!note.refused.is_empty(), "{yaml:.40}");
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?} for {yaml:.40}",
            started.elapsed()
        );
    }
}
