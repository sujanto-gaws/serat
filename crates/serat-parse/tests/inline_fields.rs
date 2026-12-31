//! The inline-field grammar and task ownership of ADR-0021 Amendment 1 §1 and §2, and
//! the frontmatter range fixes of ADR-0008 Amendment 1 §2.
//!
//! FR-STR-03, FR-STR-04, TC-031, US-10, NFR-MNT-03, C-04.

use serat_core::{Field, FieldOwner, FieldSource, FieldValue, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(source: &str) -> ParsedNote {
    CommonMarkParser::new()
        .parse(&VaultPath::new("note.md").expect("path"), source.as_bytes())
        .expect("parse")
}

/// `(key, source bytes of the value)` for every field, in the parser's order.
fn pairs(source: &str) -> Vec<(String, String)> {
    parse(source)
        .fields
        .iter()
        .map(|field| {
            (
                field.key.clone(),
                source[field.value_range.start..field.value_range.end].to_owned(),
            )
        })
        .collect()
}

fn expect(source: &str, expected: &[(&str, &str)]) {
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|&(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    assert_eq!(pairs(source), expected, "{source:?}");
}

fn only(source: &str) -> Field {
    let mut fields = parse(source).fields;
    assert_eq!(fields.len(), 1, "{source:?}: {fields:?}");
    fields.remove(0)
}

fn text(value: &str) -> FieldValue {
    FieldValue::Text(value.to_owned())
}

#[test]
fn every_row_of_the_grammar_table() {
    expect(
        "ship [due:: 2026-01-09] with (owner:: Ana)",
        &[("due", "2026-01-09"), ("owner", "Ana")],
    );

    expect("[owner:: [[Ann]]]", &[("owner", "[[Ann]]")]);
    assert_eq!(only("[owner:: [[Ann]]]").value, text("[[Ann]]"));

    expect(
        "[owner:: [Ann](people/ann.md)]",
        &[("owner", "[Ann](people/ann.md)")],
    );
    expect("(note:: f(x) holds)", &[("note", "f(x) holds")]);

    assert_eq!(
        only("[lens:: [pm, eng]]").value,
        FieldValue::List(vec![text("pm"), text("eng")])
    );

    expect("[a:: [b:: c]]", &[("a", "[b:: c]")]);
    expect("[a:: b](url)", &[]);
    expect("[[a:: b]]", &[]);
    expect("[a:: b", &[]);
    expect("[a:: x [b:: y]", &[("b", "y")]);
    expect("[ a:: b]", &[]);
    expect("\\[a:: b]", &[]);
    expect("[a::]", &[]);
    expect(
        "- due:: 2026-01-01 [est:: 3]",
        &[("due", "2026-01-01"), ("est", "3")],
    );
    expect(
        "note:: see [due:: 2026-01-01] first",
        &[("note", "see"), ("due", "2026-01-01")],
    );
    expect("note:: [due:: 2026-01-01]", &[("due", "2026-01-01")]);

    expect("owner:: [[Ann]], [[Bo]]", &[("owner", "[[Ann]], [[Bo]]")]);
    assert_eq!(
        only("owner:: [[Ann]], [[Bo]]").value,
        text("[[Ann]], [[Bo]]")
    );
    assert_eq!(only("owner:: [[Ann]]").value, text("[[Ann]]"));

    let due = only("due:: \"2026-01-09\"");
    assert_eq!(due.value, text("2026-01-09"));
    assert_eq!(due.literals, ["2026-01-09"]);
    // The byte range a write replaces still includes the quotes.
    expect("due:: \"2026-01-09\"", &[("due", "\"2026-01-09\"")]);

    let said = only("said:: \"yes\" and \"no\"");
    assert_eq!(said.value, text("\"yes\" and \"no\""));
    assert_eq!(said.literals, ["\"yes\" and \"no\""]);

    expect("see the due:: 2026-01-01 line", &[]);
}

#[test]
fn a_date_keeps_its_literal_and_is_stored_with_a_t() {
    let field = only("due:: 2026-01-09 10:30");
    assert_eq!(field.value, FieldValue::Date("2026-01-09T10:30".to_owned()));
    assert_eq!(field.literals, ["2026-01-09 10:30"]);
    for not_a_date in [
        "2026-01-01 was busy",
        "9999-99-99",
        "2026-01-01T10:00Z",
        "nan",
        "inf",
    ] {
        assert_eq!(only(&format!("k:: {not_a_date}")).value, text(not_a_date));
    }
}

#[test]
fn a_line_field_never_includes_a_trailing_block_reference() {
    expect("status:: active ^abc-1", &[("status", "active")]);
    expect("- status:: active ^abc", &[("status", "active")]);
    expect("status:: ^abc", &[]);
    expect("status:: 2^10", &[("status", "2^10")]);
}

#[test]
fn line_fields_are_found_after_indentation_markers_and_checkboxes() {
    for source in [
        "due:: x",
        "- due:: x",
        "* [ ] due:: x",
        "12. [x] due:: x",
        "3) due:: x",
        "- a\n    - due:: x",
        "- a\n\n      still the item.\n\n  due:: x",
        "text\n   due:: x",
        "\u{feff}due:: x",
        "due:: x\r\n",
    ] {
        expect(source, &[("due", "x")]);
    }
}

#[test]
fn nothing_inside_code_or_raw_html_is_a_field_at_any_depth() {
    for source in [
        // TC-031, at the top level.
        "```\nk:: v\n[k:: v]\n```\n",
        "~~~yaml\nk:: v\n~~~\n",
        "    k:: v\n",
        "a `[k:: v]` span\n",
        "`(k:: v)`\n",
        "a ``span ` [k:: v]`` here\n",
        "a `span over\nk:: v\nlines` here\n",
        // comrak misplaces both of these (see `code_span`).
        "- a `span\n      [k:: v]` here\n",
        "[r]: http://x\nsee `[k:: v]`\n",
        // Inside list items and quotes, which the walker does not visit.
        "- item\n\n  ```\n  k:: v\n  [k:: v]\n  ```\n",
        "- [ ] item\n\n  ```\n  k:: v\n  ```\n",
        "- a\n  - item\n\n    ~~~\n    k:: v\n    ~~~\n",
        "- ```\n  k:: v\n  ```\n",
        "- item\n\n        k:: v\n",
        "> ```\n> [k:: v]\n> ```\n",
        "- item `[k:: v]`\n",
        "- item\n  continued `over\n  k:: v` here\n",
        "| a |\n|---|\n| `[k:: v]` |\n",
        "> quoted `[k:: v]`\n",
        "# heading `[k:: v]`\n",
        // Raw HTML.
        "<div>\nk:: v\n[k:: v]\n</div>\n",
        "- item\n\n  <div>\n  k:: v\n  </div>\n",
        "> <div>\n> [k:: v]\n> </div>\n",
        "a <span title=\"[k:: v]\">tag</span>\n",
        "<!-- [k:: v] -->\n",
        // Links, images and wikilinks.
        "![a [k:: v]](x.png)\n",
        "[text (k:: v)](x.md)\n",
        "![[a (k:: v)]]\n",
    ] {
        expect(source, &[]);
    }
    // Between two inline tags is not inside one.
    expect("<span>[k:: v]</span>\n", &[("k", "v")]);
    // A field after code on the same line is still found.
    expect("`[a:: b]` then [k:: v]\n", &[("k", "v")]);
    // Wikilinks and tags skip nested code too.
    assert!(
        parse("- item\n\n  ```\n  [[x]] #y\n  ```\n")
            .links
            .is_empty()
    );
}

#[test]
fn a_bracket_in_code_or_after_a_backslash_does_not_count() {
    expect("[a:: `]` b]", &[("a", "`]` b")]);
    expect("[a:: \\] b]", &[("a", "\\] b")]);
}

#[test]
fn many_unclosed_openers_on_one_line_are_one_pass() {
    let source = "[a:: ".repeat(20_000);
    assert!(parse(&source).fields.len() <= 1);
}

#[test]
fn fields_in_headings_tables_and_quotes_are_found() {
    for source in [
        "## Title [k:: v]\n",
        "| [k:: v] |\n|---|\n",
        "> see (k:: v)\n",
    ] {
        expect(source, &[("k", "v")]);
    }
}

#[test]
fn a_field_in_a_dropped_construct_has_no_block_and_is_not_emitted() {
    expect("ref[^1]\n\n[^1]: [k:: v]\n", &[]);
}

#[test]
fn each_occurrence_gives_one_field_on_its_innermost_block_in_byte_order() {
    let parsed = parse("- a:: 1\n  - b:: 2\n    - c:: 3\n  d:: 4\n- e:: 5\n");
    let keys: Vec<&str> = parsed.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["a", "b", "c", "d", "e"]);
    let ords: Vec<Option<u32>> = parsed.fields.iter().map(|f| f.block_ord).collect();
    // `d::` is a lazy continuation of the innermost paragraph, so it is that item's.
    assert_eq!(ords, [Some(0), Some(1), Some(2), Some(2), Some(3)]);
}

/// The owner of each field of `source`, by key.
fn owners(source: &str) -> Vec<(String, FieldOwner)> {
    parse(source)
        .fields
        .iter()
        .map(|f| (f.key.clone(), f.owner))
        .collect()
}

#[test]
fn every_row_of_the_task_table() {
    use FieldOwner::{Note, Task, UnlistedTask};
    for (source, expected) in [
        // On the checkbox line.
        ("- [ ] ship [due:: x]", vec![("due", Task)]),
        ("- [x] due:: x", vec![("due", Task)]),
        // On a continuation line, indented or not.
        ("- [ ] Draft\n  est:: 6", vec![("est", Task)]),
        ("- [ ] Draft\nest:: 6", vec![("est", Task)]),
        // A later paragraph or a quote inside the same item.
        ("- [ ] t\n\n  est:: 6", vec![("est", Task)]),
        ("- [ ] t\n\n  > [est:: 6]", vec![("est", Task)]),
        // A plain child bullet is the note's.
        ("- [ ] t\n  - due:: x", vec![("due", Note)]),
        // A child checkbox: the child task only.
        ("- [ ] t\n  - [ ] c [due:: x]", vec![("due", Task)]),
        // A checkbox under a plain bullet.
        ("- p\n  - [ ] c [due:: x]", vec![("due", Task)]),
        // A checkbox inside a quote or callout has no task row.
        ("> - [ ] c [due:: x]", vec![("due", UnlistedTask)]),
        (
            "> [!todo]\n> - [ ] c [due:: x]",
            vec![("due", UnlistedTask)],
        ),
        (
            "- [ ] t\n\n  > - [ ] c [due:: x]",
            vec![("due", UnlistedTask)],
        ),
        // Ordinary positions.
        ("- item [due:: x]", vec![("due", Note)]),
        ("due:: x\n\n- [ ] t", vec![("due", Note)]),
        ("- [ ] t\n\ndue:: x", vec![("due", Note)]),
    ] {
        let expected: Vec<(String, FieldOwner)> = expected
            .into_iter()
            .map(|(k, o)| (k.to_owned(), o))
            .collect();
        assert_eq!(owners(source), expected, "{source:?}");
    }
    // The child checkbox's field is on the child's block.
    let parsed = parse("- [ ] t\n  - [ ] c [due:: x]");
    assert_eq!(parsed.fields[0].block_ord, Some(parsed.tasks[1].block_ord));
}

#[test]
fn task_text_is_the_line_without_the_ranges_the_scan_found() {
    for (source, expected) in [
        ("- [ ] ship [due:: 2026-01-09] today", "ship today"),
        ("- [ ] due:: 2026-01-09", ""),
        ("- [ ] [due:: x] (est:: 3)", ""),
        ("- [ ] ship\n  due:: x", "ship"),
        ("- [ ] ship [[Ann]] [owner:: [[Bo]]] ^t1", "ship [[Ann]]"),
        // Not fields, so they stay.
        (
            "- [ ] keep `[a:: b]` and [a:: b](u) [c:: d]",
            "keep [a:: b] and a:: b",
        ),
        // What is left after the cut is still this line's text, not a list.
        ("- [ ] [k:: v] - x", "- x"),
        ("- [ ] ship [k:: v]\n  - child", "ship"),
    ] {
        assert_eq!(parse(source).tasks[0].text, expected, "{source:?}");
    }
}

#[test]
fn a_trailing_comment_is_outside_the_value_and_the_colon_may_have_spaces() {
    let source = "---\nstatus: active # why\ndue  :  2026-01-09\t# when\ntype: project # main\n\
                  title: Apollo # draft\nlens: [pm, eng] # both\nq: \"a # b\" # c\n\
                  r: ['x # y', z] # c\ns: a#b\nt: it's # c\n---\n";
    let parsed = parse(source);
    assert_eq!(parsed.note_type.as_deref(), Some("project"));
    assert_eq!(parsed.title.as_deref(), Some("Apollo"));
    expect(
        source,
        &[
            ("status", "active"),
            ("due", "2026-01-09"),
            ("type", "project"),
            ("title", "Apollo"),
            ("lens", "[pm, eng]"),
            ("q", "\"a # b\""),
            ("r", "['x # y', z]"),
            ("s", "a#b"),
            ("t", "it's"),
        ],
    );
    let lens = parsed
        .fields
        .iter()
        .find(|f| f.key == "lens")
        .expect("lens");
    assert_eq!(lens.value, FieldValue::List(vec![text("pm"), text("eng")]));
}

#[test]
fn a_quoted_frontmatter_scalar_is_text_and_its_literal_has_no_quotes() {
    let parsed =
        parse("---\ny: \"2026\"\nn: 007\nl: [\"1\", 2]\nb:\n  - True\n  - \"x\" # c\n---\n");
    let rows: Vec<(&str, FieldValue, &str)> = parsed
        .fields
        .iter()
        .flat_map(|f| {
            f.scalars()
                .map(|(value, literal)| (f.key.as_str(), value.clone(), literal))
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("y", text("2026"), "2026"),
            ("n", FieldValue::Num(7.0), "007"),
            ("l", text("1"), "1"),
            ("l", FieldValue::Num(2.0), "2"),
            ("b", FieldValue::Bool(true), "True"),
            ("b", text("x"), "x"),
        ]
    );
}

/// A small deterministic generator: the failing case is the seed.
struct Lcg(u64);

impl Lcg {
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        from[(self.0 >> 33) as usize % from.len()]
    }
}

const PIECES: &[&str] = &[
    "due:: 2026-01-09",
    "status : active # why",
    "[k:: v]",
    "(est:: 3)",
    "[o:: [[Ann]]]",
    "note:: see ",
    "q:: \"quoted\"",
    " ^ref",
    "- ",
    "- [ ] ",
    "  ",
    "> ",
    "\n",
    "\n",
    "\n\n",
    "```\n",
    "`",
    "<div>",
    "word é ",
    "[",
    "]",
    "(",
    ")",
    "\\",
    // Spaced, so that a bracketed field before it is not a link reference
    // definition, whose label an edit would legitimately change.
    " ::",
    "\r\n",
    "|",
    "# ",
];

#[test]
fn every_range_holds_its_literal_and_a_value_edit_moves_nothing_else() {
    let mut rng = Lcg(240);
    let mut edited = 0_u32;
    for case in 0..20_000 {
        let mut source = if case % 3 == 0 {
            "---\nstatus : active # why\nlens: [a, b]\n---\n".to_owned()
        } else {
            String::new()
        };
        for _ in 0..24 {
            source.push_str(rng.pick(PIECES));
        }
        let before = parse(&source);
        let mut previous_end = 0;
        for field in &before.fields {
            let value = &source[field.value_range.start..field.value_range.end];
            for (_, literal) in field.scalars() {
                assert!(value.contains(literal), "{source:?}: {literal:?}");
            }
            if field.source == FieldSource::Inline {
                assert!(field.range.start >= previous_end, "overlap: {source:?}");
                previous_end = field.range.end;
                assert!(field.range.start <= field.value_range.start, "{source:?}");
                assert!(field.value_range.end <= field.range.end, "{source:?}");
            }
        }

        // Replace one plain value with another of a different length, as a patch
        // would, and every other field must keep its key and its bytes.
        let Some(target) = before.fields.iter().position(|f| {
            let value = &source[f.value_range.start..f.value_range.end];
            matches!(
                f.value,
                FieldValue::Text(_) | FieldValue::Num(_) | FieldValue::Date(_)
            ) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        }) else {
            continue;
        };
        let range = before.fields[target].value_range;
        let mut after = source.clone();
        after.replace_range(range.start..range.end, "replacement77");
        let keys = |note: &ParsedNote, of: &str| -> Vec<(String, String)> {
            note.fields
                .iter()
                .map(|f| {
                    (
                        f.key.clone(),
                        of[f.value_range.start..f.value_range.end].to_owned(),
                    )
                })
                .collect()
        };
        let mut expected = keys(&before, &source);
        expected[target].1 = "replacement77".to_owned();
        assert_eq!(
            keys(&parse(&after), &after),
            expected,
            "case {case}: {source:?}"
        );
        edited += 1;
    }
    assert!(edited > 1_000, "only {edited} cases exercised an edit");
}

/// comrak reports a paragraph's inline nodes lines early after a link reference
/// definition: nothing in code, a link or raw HTML may become a field for it.
#[test]
fn positions_are_right_after_a_link_reference_definition() {
    for body in [
        "see `a` `[k:: v]`\n",
        "see `a` `b` `[k:: v]`\n",
        "[a:: b](url)\n",
        "<b t=\"[k:: v]\">\n",
        "see [a:: b][r] and\n`[k:: v]`\n",
    ] {
        for doc in [
            format!("[r]: http://x\n{body}"),
            format!("[r]:\nhttp://x\n\"t\"\n[s]: u\n{body}"),
            format!("> [r]: http://x\n> {}", body.replace('\n', "\n> ")),
            format!("- [r]: http://x\n  {}", body.replace('\n', "\n  ")),
        ] {
            let note = parse(&doc);
            assert!(note.fields.is_empty(), "{doc:?}: {:?}", note.fields);
        }
    }
    let note = parse("[r]: http://x\nsee `a` [k:: v] [t][R]\n");
    assert_eq!(note.fields.len(), 1);
    assert_eq!(note.fields[0].range.start, 22);
    assert_eq!(note.blocks[0].text, "see a [k:: v] t");
    assert_eq!(note.links.len(), 1);
}

#[test]
fn a_tasks_text_keeps_reference_links_and_loses_fields_after_a_nested_list() {
    let note = parse("- [ ] see [text][r] due:: x\n\n[r]: u\n");
    assert_eq!(note.tasks[0].text, "see text due:: x");
    let note = parse("- [ ] see [text][r] [due:: x]\n\n[r]: u\n");
    assert_eq!(note.tasks[0].text, "see text");
    let note = parse("- [ ] one\n  - x\n\n  due:: later\n");
    assert_eq!(note.tasks[0].text, "one");
}

#[test]
fn a_parents_fields_after_its_children_keep_their_owner() {
    let note = parse("- [ ] p\n  - a:: 1\n  - [ ] b:: 2\n\n  c:: 3\n\nd:: 4\n");
    let owners: Vec<_> = note
        .fields
        .iter()
        .map(|f| (f.key.as_str(), f.owner))
        .collect();
    assert_eq!(
        owners,
        [
            ("a", FieldOwner::Note),
            ("b", FieldOwner::Task),
            ("c", FieldOwner::Task),
            ("d", FieldOwner::Note),
        ]
    );
}

#[test]
fn long_titles_and_many_definitions_are_stripped_whole() {
    for title in ["\"a\nb\nc\nd\ne\"", "'a\\'\nb\nc\nd'", "(\na\nb\nc\n)"] {
        let note = parse(&format!("[r]: u {title}\n[s]: u\nsee [t][r] `[k:: v]`\n"));
        assert!(note.fields.is_empty(), "{title:?}: {:?}", note.fields);
        assert_eq!(note.blocks[0].text, "see t [k:: v]", "{title:?}");
        assert_eq!(note.links.len(), 1, "{title:?}");
    }
    let many: String = (0..4_000).map(|i| format!("[r{i}]: u\n")).collect();
    let note = parse(&format!("{many}[r1] `[k:: v]`\n"));
    assert!(note.fields.is_empty());
    assert_eq!(note.blocks[0].text, "r1 [k:: v]");
}

/// Inline fields share the frontmatter's list reader (#379, architecture §4.5).
#[test]
fn a_bracket_that_closes_before_the_end_is_text_and_links_make_a_list() {
    assert_eq!(only("k:: [a][b]").value, text("[a][b]"));
    assert_eq!(only("k:: [a] b").value, text("[a] b"));
    assert_eq!(
        only("k:: [[A](u), [B](v)]").value,
        FieldValue::List(vec![text("[A](u)"), text("[B](v)")])
    );
    assert_eq!(only("k:: [[A]], [[B]]").value, text("[[A]], [[B]]"));
}
