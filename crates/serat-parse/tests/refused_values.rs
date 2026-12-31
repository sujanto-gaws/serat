//! Frontmatter values the parser refuses or reads only in part (task #379; FR-STR-01,
//! FR-STR-03, US-09). `fields`, the title and the type are pinned beside the report: a
//! refused key has none of them.

use std::time::{Duration, Instant};

use serat_core::{FieldSource, NoteParser, ParsedNote, RefusalReason, RefusedKey, VaultPath};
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

/// The reader takes part of `k`'s value, so none of it is kept: no field.
fn part(yaml: &str, reason: RefusalReason) {
    assert_eq!(
        report(yaml),
        [("k".to_owned(), reason, true, vec![])],
        "{yaml:?}"
    );
    assert_eq!(stored(yaml, "k"), None, "{yaml:?}");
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
    list("k:\n  - |\n    text\n", &[(BlockText, 1)]);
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
fn a_block_text_is_reported_and_gives_no_field() {
    for header in ["|", ">", "|-", ">+", "|2"] {
        part(&format!("k: {header}\n  one\n  two\n"), BlockText);
    }
    part("k: |\n", BlockText);
    part("k: | # note\n  one\n", BlockText);
    // The header on the next line.
    lost("k:\n  |\n  one\n", BlockText);
    // With an indent digit and nothing below it is text.
    assert_eq!(stored("k: > 5\n", "k"), Some(vec!["> 5".to_owned()]));
    assert_eq!(stored("k: >5\n", "k"), Some(vec![">5".to_owned()]));
}

#[test]
fn a_plain_value_that_continues_gives_no_field() {
    part("k: first\n  second\n", Continued);
    part("k: first\n\n  second\n", Continued);
    part("k: first\n# c\n  second\n", Continued);
    part("k: [[A]]\n  more\n", Continued);
    part("k: 2026-01-01\n\t and more\n", Continued);
    part("k: first\n  - second\n", Continued);
    assert_eq!(continued_quoted("k: first\n  second\n"), 0);
    // Starting on the next line, it gives nothing at all.
    lost("k:\n  first\n  second\n", Continued);
    lost("k:\n  only\n", Continued);
    // A flow list left open, with or without more lines.
    part("k: [a, b\n", Continued);
    part("k: [a,\n  b]\n", Continued);
}

#[test]
fn a_quoted_value_that_continues_gives_no_field() {
    part("k: \"first\n  second\"\n", Continued);
    part("k: 'first\n  second'\n", Continued);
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
    part("k: \"abc\n", Quote);
    // Never closed, with lines below: `quote`, not `continued`.
    part("k: \"abc\n  def\n", Quote);
    part("k: 'abc\n  it''s\n", Quote);
    lost("k:\n  \"abc\n", Quote);
    lost("k:\n  \"abc\n  def\n", Quote);
    assert_eq!(continued_quoted("k: \"abc\n  def\n"), 0);
    // Text after a closing quote is the value as written.
    for value in ["\"a\" b", "\"yes\" and \"no\"", "'a' 'b'", "\"a\", \"b\""] {
        let yaml = format!("k: {value}\n");
        assert_eq!(report(&yaml), [], "{value}");
        assert_eq!(stored(&yaml, "k"), Some(vec![value.to_owned()]), "{value}");
    }
    part("k: \"a\"\n  more\n", Continued);
    assert_eq!(continued_quoted("k: \"a\"\n  more\n"), 1);
    assert_eq!(continued_quoted("k: \"a\" b\n  more\n"), 0);
    assert_eq!(continued_quoted("k:\n  - \"a\"\n    more\n"), 1);
    assert_eq!(report("k: \"a # b\" # c\n"), []);
    assert_eq!(report("k: 'it''s'\n"), []);
}

/// Architecture §4.5: a value whole on its key's line is read, on that line, as an
/// item of a flow list and as an item of a block list; for `title` and `type` too.
#[test]
fn a_value_whole_on_its_line_is_read_in_every_place() {
    let scalars = [
        "@jane",
        "%x",
        "`x`",
        ">= 3",
        "> 5",
        ">5",
        "|x",
        "-x",
        "? a",
        "\"a\" b",
        "[Title](http://a.b)",
        "[a] b",
        "[a][b]",
        "&x one",
        "*x",
        "!t one",
        "!!str x",
    ];
    for value in scalars {
        for end in ["\n", "\r\n", " # c\n"] {
            let yaml = format!("k: {value}{end}title: {value}{end}type: {value}{end}");
            let note = parse(&yaml);
            assert_eq!(note.refused, [], "{yaml:?}");
            assert_eq!(stored(&yaml, "k"), Some(vec![value.to_owned()]), "{yaml:?}");
            assert_eq!(note.title.as_deref(), Some(value), "{yaml:?}");
            assert_eq!(note.note_type.as_deref(), Some(value), "{yaml:?}");
        }
        let two = Some(vec![value.to_owned(), "y".to_owned()]);
        for yaml in [
            format!("k: [{value}, y]\n"),
            format!("k:\n  - {value}\n  - y\n"),
            format!("k:\r\n  - {value}\r\n  - y\r\n"),
        ] {
            assert_eq!(report(&yaml), [], "{yaml:?}");
            assert_eq!(stored(&yaml, "k"), two, "{yaml:?}");
        }
    }
    // Forms that differ between the places.
    for value in [
        "-",
        "- a",
        "{a: b}",
        "[a: 1]",
        "{}",
        "{a: \"}\"}",
        "{a: \"x # y\"}",
    ] {
        let yaml = format!("k: {value}\n");
        if value != "[a: 1]" {
            assert_eq!(report(&yaml), [], "{yaml:?}");
            assert_eq!(stored(&yaml, "k"), Some(vec![value.to_owned()]), "{yaml:?}");
        }
    }
    for (yaml, items) in [
        ("k: [a: 1]\n", vec!["a: 1"]),
        ("k: [\"a\": b]\n", vec!["\"a\": b"]),
        ("k: [-, - b]\n", vec!["-", "- b"]),
        ("k: [[T](u), [B](v)]\n", vec!["[T](u)", "[B](v)"]),
        ("k: [*.rs, *.ts]\n", vec!["*.rs", "*.ts"]),
    ] {
        assert_eq!(report(yaml), [], "{yaml:?}");
        let items = items.into_iter().map(str::to_owned).collect();
        assert_eq!(stored(yaml, "k"), Some(items), "{yaml:?}");
    }
}

#[test]
fn what_is_missing_a_part_is_refused_and_anchors_below_a_key_are_syntax() {
    for value in ["[", "{", "[0, 5)", "{a: 1", "[a, {b"] {
        part(&format!("k: {value}\n"), Continued);
    }
    // The line at the key's indent is not the value's: it is read as its own key.
    for (yaml, own) in [
        ("p: {a: 1,\ntype: evil}\n", "evil}"),
        ("p: [a,\ntype: evil]\n", "evil]"),
    ] {
        let note = parse(yaml);
        assert_eq!(stored(yaml, "p"), None, "{yaml:?}");
        assert_eq!(note.refused[0].reason, Continued, "{yaml:?}");
        assert_eq!(stored(yaml, "type"), Some(vec![own.to_owned()]), "{yaml:?}");
    }
    lost("k:\n  [a, b]\n", Continued);
    lost("k:\n  [[A]]\n", Continued);
    for below in ["@x", "%x", "`x`", "\"a\" b", "> 3"] {
        lost(&format!("k:\n  {below}\n"), Continued);
    }
    lost("k:\n  &x\n", Syntax);
    lost("k:\n  &x one\n", Syntax);
    list("k:\n  -\n    [[A]]\n", &[(Continued, 1)]);
    // Plain text that only begins with these characters' neighbours.
    for value in ["-1", "?x", "a & b", "C# notes", "x: y", "(a)", "a|b"] {
        assert_eq!(report(&format!("k: {value}\n")), [], "{value}");
    }
}

/// A list at the key's own indent below a value belongs to the key (#379).
#[test]
fn a_list_below_a_value_refuses_it() {
    for yaml in [
        "k: a\n- b\n- c\n",
        "k: [a]\n# c\n- b\n",
        "k: \"a\"\r\n- b\r\n",
    ] {
        part(yaml, Continued);
    }
    let yaml = "k: a\n- type: x\n  type: y\nj: 1\n";
    assert_eq!(parse(yaml).note_type, None);
    assert_eq!(stored(yaml, "j"), Some(vec!["1".to_owned()]));
}

/// Lines indented below a line that is not a key are never keys.
#[test]
fn lines_below_no_key_set_no_key_and_no_type() {
    for head in ["just text", "- name: x", "a/b:1", "{", "a b: 1", "k:one"] {
        for end in ["\n", "\r\n"] {
            let yaml = format!("{head}{end}  type: evil{end}  j: 2{end}own: 1{end}");
            let note = parse(&yaml);
            assert_eq!(note.note_type, None, "{yaml:?}");
            assert_eq!(stored(&yaml, "j"), None, "{yaml:?}");
            assert_eq!(stored(&yaml, "own"), Some(vec!["1".to_owned()]), "{yaml:?}");
        }
    }
    // A comment holds no lines.
    assert_eq!(stored("# c\n  j: 2\n", "j"), Some(vec!["2".to_owned()]));
}

#[test]
fn a_flow_list_reports_the_items_it_does_not_read_as_written() {
    let flow = |yaml: &str, items: &[(RefusalReason, u32)]| {
        assert_eq!(
            report(yaml),
            [("k".to_owned(), items[0].0, true, items.to_vec())],
            "{yaml:?}"
        );
        assert_eq!(stored(yaml, "k"), None, "{yaml:?}");
    };
    flow("k: [a, [[B]]]\n", &[(UnquotedLink, 1)]);
    flow("k: [a, [b]]\n", &[(Nested, 1)]);
    flow("k: [{a: 1}]\n", &[(Nested, 1)]);
    flow("k: [\"a, b]\n", &[(Quote, 1)]);
    // A list of links written as a value is one text.
    flow("k: [[[A]], [[B]]]\n", &[(UnquotedLink, 2)]);
    flow("k: [[a], b]\n", &[(Nested, 1)]);
    for fine in [
        "k: []\n",
        "k: [a, b]\n",
        "k: [2026-01-01, -3]\n",
        "k: [\"[[A]]\", 'b: c']\n",
        "k: [a, b] # [c]\n",
        "k: [[A]]\n",
        "k: [[A]], [[B]]\n",
        "k: [@x, \"a\" b, [Title](url), &x]\n",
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

/// `due:2026-01-01` is not a key and its value, as YAML reads it. It is reported under
/// the name a type would declare.
#[test]
fn a_line_with_no_space_after_the_first_colon_is_no_property() {
    for (yaml, key) in [
        ("due:2026-01-01\n", "due"),
        ("https://example.com\n", "https"),
        ("k:\"x\n", "k"),
        ("k:#c\n", "k"),
        ("k:#c\n  - a\n", "k"),
        ("k:#c\n- a\n", "k"),
        ("\"due\":2026-01-01\n", "due"),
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
            (key, Syntax, false, Some(RefusedKey::NoSpace)),
            "{yaml:?}"
        );
    }
    let note = parse("type:meeting\ntitle:T\n");
    // The title falls back to the file's name.
    assert_eq!((note.note_type, note.title.as_deref()), (None, Some("n")));
    assert_eq!(note.refused.len(), 2);
    // A key ends at the first colon that something separates.
    assert!(parse("a:b/c: 1\r\n").fields.is_empty());
    assert_eq!(stored("a: b:c\n", "a"), Some(vec!["b:c".to_owned()]));
    // Lines below belong to it.
    assert_eq!(parse("k:one\n  j: two\n").fields, []);
    // A space, a tab or the end of the line is enough.
    for fine in ["k: v\n", "k:\tv\n", "k:\r\n", "k : v:w\n", "k:\n  - a:b\n"] {
        assert_eq!(report(fine), [], "{fine:?}");
    }
}

/// A line below a value is that value's: it gives no field and sets no type.
#[test]
fn lines_below_a_value_make_no_field_and_set_no_type() {
    let counts = |yaml: &str| {
        let note = parse(yaml);
        assert_eq!(note.refused.len(), 1, "{yaml:?}: {:?}", note.refused);
        assert!(
            note.fields.iter().all(|f| f.key == "j"),
            "{yaml:?}: {:?}",
            note.fields
        );
        assert_eq!(note.note_type, None, "{yaml:?}");
        (note.refused[0].false_keys, note.refused[0].false_types)
    };

    assert_eq!(counts("desc: |\n  type: project\n"), (1, 1));
    assert_eq!(counts("note: one\n  status: done\n"), (1, 0));
    // A list below the value, a bad key, and a line that would itself be refused.
    assert_eq!(counts("d: |\n  k:\n    - a\n  j: [x\n"), (2, 0));
    assert_eq!(counts("due date: |\n  type: t\n"), (1, 1));
    assert_eq!(counts("d: \"a\n  b c: \"y\n  d\"\n"), (0, 0));
    assert_eq!(counts("k: |\n  a\nj: 1\n"), (0, 0));
    assert_eq!(counts("m:\n  type: t\n"), (0, 0));

    // A key after the value is the author's own.
    assert_eq!(parse("k: |\n  a\nj: \"x\n").refused.len(), 2);
    assert_eq!(stored("k: |\n  a\nj: 1\n", "j"), Some(vec!["1".to_owned()]));
}

#[test]
fn crlf_and_tabs_are_read_alike() {
    part("k: first\r\n  second\r\n", Continued);
    part("k: |\r\n  a\r\n", BlockText);
    lost("k:\r\n\ta: 1\r\n", Nested);
    list("k:\r\n\t- ok\r\n\t- [[A]]\r\n", &[(UnquotedLink, 1)]);
    assert_eq!(report("k:\r\n  - a\r\n  - b\r\nj: x\r\n"), []);
}

/// A refused value leaves no field, no title and no type. What is read on the key's
/// own line as the text written stays.
#[test]
fn a_refused_value_leaves_no_field_title_or_type() {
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
    let keys: Vec<&str> = note.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["title", "type", "j"]);
    assert_eq!(note.refused.len(), 8);

    let note = parse("title: first\n  more\ntype: |\n  t\n");
    assert_eq!((note.title.as_deref(), note.note_type), (Some("n"), None));
    // A key written twice, once refused: neither is kept.
    assert!(parse("k: ok\nk: \"x\n").fields.is_empty());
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
