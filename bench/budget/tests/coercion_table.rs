//! FR-STR-05's coercion table, from the file as written to the typed columns (task
//! #266; FR-STR-01, FR-STR-02, FR-STR-05, US-09, US-11; ADR-0021 decision 4 and Amendment 1
//! §3).
//!
//! Every case is written both as frontmatter and as an inline field, and indexed both
//! after its type note (coerced on the way in) and before it (re-coerced). The four
//! must agree. serat-core tests the coercion functions alone; this is the parser, the
//! writer and the registry together.

use std::path::PathBuf;

use serat_core::{IndexWriter, ScalarKind, VaultPath, Violation};
use serat_index::{IndexHandle, Reader, index_path, schema};
use serat_parse::CommonMarkParser;

const TYPE_NOTE: &str = "---
type: type
name: t
fields:
  - name: s
  - name: n
    type: number
  - name: d
    type: date
  - name: b
    type: boolean
  - name: e
    values: [open, done]
  - name: en
    type: number
    values: [1, 2]
  - name: ls
    type: list
  - name: ln
    type: list
    items: number
  - name: ld
    type: list
    items: date
  - name: lb
    type: list
    items: boolean
  - name: ed
    type: date
    values: [2026-01-09, 2026-01-10 08:00]
  - name: eb
    type: boolean
    values: [true]
  - name: el
    type: list
    values: [a, b]
  - name: eln
    type: list
    items: number
    values: [1, 2]
---
";

/// `(val_text, lit_kind, val_num, val_date, val_bool)`.
type Row = (String, String, Option<f64>, Option<String>, Option<bool>);

fn text(literal: &str, lit: &str) -> Row {
    (literal.to_owned(), lit.to_owned(), None, None, None)
}

fn num(literal: &str, lit: &str, value: f64) -> Row {
    (literal.to_owned(), lit.to_owned(), Some(value), None, None)
}

fn date(literal: &str, lit: &str, stored: &str) -> Row {
    let stored = Some(stored.to_owned());
    (literal.to_owned(), lit.to_owned(), None, stored, None)
}

fn boolean(literal: &str, lit: &str, value: bool) -> Row {
    (literal.to_owned(), lit.to_owned(), None, None, Some(value))
}

enum Bad {
    Kind(&'static str, ScalarKind),
    Value(&'static str),
    Several(u32),
}

/// `(field, as written, rows, violations)`.
type Case = (&'static str, &'static str, Vec<Row>, Vec<Bad>);

fn cases() -> Vec<Case> {
    use ScalarKind::{Boolean, Date, Number};
    let ok = Vec::new;
    let mut cases: Vec<Case> = Vec::new();

    // text: everything is accepted and no typed column is set.
    for (written, literal, lit) in [
        ("plain words", "plain words", "text"),
        ("007", "007", "num"),
        ("true", "true", "bool"),
        ("2026-01-09", "2026-01-09", "date"),
        ("\"42\"", "42", "text"),
        ("'2026-01-09'", "2026-01-09", "text"),
    ] {
        cases.push(("s", written, vec![text(literal, lit)], ok()));
    }

    for (written, literal, lit, value) in [
        ("42", "42", "num", 42.0),
        ("-2.5", "-2.5", "num", -2.5),
        ("007", "007", "num", 7.0),
        ("1e3", "1e3", "num", 1000.0),
        ("\"42\"", "42", "text", 42.0),
        ("'-2.5'", "-2.5", "text", -2.5),
    ] {
        cases.push(("n", written, vec![num(literal, lit, value)], ok()));
    }
    for literal in ["nan", "inf", "1e999", "1,5", "big", "true", "2026-01-09"] {
        let lit = match literal {
            "true" => "bool",
            "2026-01-09" => "date",
            _ => "text",
        };
        let bad = vec![Bad::Kind(literal, Number)];
        cases.push(("n", literal, vec![text(literal, lit)], bad));
    }

    for (written, literal, lit, stored) in [
        ("2026-01-09", "2026-01-09", "date", "2026-01-09"),
        ("2024-02-29", "2024-02-29", "date", "2024-02-29"),
        (
            "2026-01-09 10:05",
            "2026-01-09 10:05",
            "date",
            "2026-01-09T10:05",
        ),
        (
            "2026-01-09T10:05",
            "2026-01-09T10:05",
            "date",
            "2026-01-09T10:05",
        ),
        (
            "2026-01-09T10:05:59",
            "2026-01-09T10:05:59",
            "date",
            "2026-01-09T10:05:59",
        ),
        (
            "2026-01-09 10:05:59.123",
            "2026-01-09 10:05:59.123",
            "date",
            "2026-01-09T10:05:59.123",
        ),
        ("\"2026-01-09\"", "2026-01-09", "text", "2026-01-09"),
        (
            "\"2026-01-09 10:05\"",
            "2026-01-09 10:05",
            "text",
            "2026-01-09T10:05",
        ),
    ] {
        cases.push(("d", written, vec![date(literal, lit, stored)], ok()));
    }
    for literal in [
        "soon",
        "2026-02-30",
        "2026-01-09 and later",
        "2026-01-09T10:00Z",
        "2026-01-09T10:00:00+02:00",
        "2026-01-09 10:05:59.12",
    ] {
        let bad = vec![Bad::Kind(literal, Date)];
        cases.push(("d", literal, vec![text(literal, "text")], bad));
    }

    for (written, literal, lit, value) in [
        ("true", "true", "bool", true),
        ("FALSE", "FALSE", "bool", false),
        ("True", "True", "bool", true),
        ("\"true\"", "true", "text", true),
    ] {
        cases.push(("b", written, vec![boolean(literal, lit, value)], ok()));
    }
    for (literal, lit) in [("yes", "text"), ("1", "num")] {
        let bad = vec![Bad::Kind(literal, Boolean)];
        cases.push(("b", literal, vec![text(literal, lit)], bad));
    }

    // Enumerations compare the literal exactly.
    cases.push(("e", "open", vec![text("open", "text")], ok()));
    cases.push(("e", "\"done\"", vec![text("done", "text")], ok()));
    for literal in ["Open", "lost"] {
        let bad = vec![Bad::Value(literal)];
        cases.push(("e", literal, vec![text(literal, "text")], bad));
    }
    cases.push(("en", "1", vec![num("1", "num", 1.0)], ok()));
    cases.push(("en", "\"2\"", vec![num("2", "text", 2.0)], ok()));
    for (literal, value) in [("1.0", 1.0), ("3", 3.0)] {
        let bad = vec![Bad::Value(literal)];
        cases.push(("en", literal, vec![num(literal, "num", value)], bad));
    }

    let day = date("2026-01-09", "date", "2026-01-09");
    cases.push(("ed", "2026-01-09", vec![day], ok()));
    let row = date("2026-01-10 08:00", "text", "2026-01-10T08:00");
    cases.push(("ed", "\"2026-01-10 08:00\"", vec![row], ok()));
    // The same instant written with `T` is not the literal the enumeration holds.
    for (literal, stored) in [
        ("2026-01-10T08:00", "2026-01-10T08:00"),
        ("2026-01-11", "2026-01-11"),
    ] {
        let row = date(literal, "date", stored);
        cases.push(("ed", literal, vec![row], vec![Bad::Value(literal)]));
    }
    cases.push(("eb", "true", vec![boolean("true", "bool", true)], ok()));
    for (literal, value) in [("TRUE", true), ("false", false)] {
        let row = boolean(literal, "bool", value);
        cases.push(("eb", literal, vec![row], vec![Bad::Value(literal)]));
    }
    // A value of the wrong kind is reported as that, not also as outside the values.
    let bad = vec![Bad::Kind("soon", Date)];
    cases.push(("ed", "soon", vec![text("soon", "text")], bad));
    // Each list item is checked against the enumeration by itself.
    cases.push((
        "el",
        "[a, c, B]",
        vec![text("a", "text"), text("c", "text"), text("B", "text")],
        vec![Bad::Value("c"), Bad::Value("B")],
    ));
    cases.push(("el", "b", vec![text("b", "text")], ok()));
    cases.push((
        "eln",
        "[2, 3, x]",
        vec![
            num("2", "num", 2.0),
            num("3", "num", 3.0),
            text("x", "text"),
        ],
        vec![Bad::Value("3"), Bad::Kind("x", Number)],
    ));

    // Lists: each item by `items`; a scalar is a list of one.
    cases.push((
        "ls",
        "[007, b]",
        vec![text("007", "num"), text("b", "text")],
        ok(),
    ));
    cases.push(("ln", "5", vec![num("5", "num", 5.0)], ok()));
    cases.push((
        "ln",
        "[1, \"2\", x]",
        vec![
            num("1", "num", 1.0),
            num("2", "text", 2.0),
            text("x", "text"),
        ],
        vec![Bad::Kind("x", Number)],
    ));
    cases.push((
        "ld",
        "[2026-01-09, \"2026-01-10 08:00\", soon]",
        vec![
            date("2026-01-09", "date", "2026-01-09"),
            date("2026-01-10 08:00", "text", "2026-01-10T08:00"),
            text("soon", "text"),
        ],
        vec![Bad::Kind("soon", Date)],
    ));
    cases.push((
        "lb",
        "[true, maybe]",
        vec![boolean("true", "bool", true), text("maybe", "text")],
        vec![Bad::Kind("maybe", Boolean)],
    ));
    // A list on a scalar field: both rows kept and coerced, and it is reported.
    cases.push((
        "n",
        "[1, 2]",
        vec![num("1", "num", 1.0), num("2", "num", 2.0)],
        vec![Bad::Several(2)],
    ));
    cases
}

struct Vault(PathBuf, Option<IndexHandle>);

impl Vault {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("budget-coerce-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("vault")).expect("mkdir");
        let handle = IndexHandle::open(&root.join("index")).expect("open");
        Self(root, Some(handle))
    }

    fn save(&self, path: &str, content: &str) {
        let dir = self.0.join("vault");
        std::fs::write(dir.join(path), content).expect("write");
        let vault = serat_vault::Vault::open(dir).expect("vault");
        let path = VaultPath::new(path).expect("path");
        let handle = self.1.as_ref().expect("open");
        handle
            .apply(&vault, &CommonMarkParser, &vault, &path)
            .expect("apply");
        handle.writer().flush().expect("flush");
    }

    fn check(&self, path: &str, case: &Case, context: &str) {
        let (field, written, rows, bad) = case;
        let index = index_path(&self.0.join("index"));
        let context = format!("{context}: {field} = {written}");
        let conn = schema::open(&index).expect("open");
        let found: Vec<Row> = conn
            .prepare(
                "SELECT f.val_text, f.lit_kind, f.val_num, f.val_date, f.val_bool
                   FROM fields f JOIN notes n ON n.id = f.note_id
                  WHERE n.path = ?1 AND f.key = ?2 ORDER BY f.id",
            )
            .expect("prepare")
            .query_map([path, field], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(&found, rows, "{context}");
        let field = (*field).to_owned();
        let expected: Vec<Violation> = bad
            .iter()
            .map(|bad| match bad {
                Bad::Kind(value, expected) => Violation::NotCoercible {
                    field: field.clone(),
                    value: (*value).to_owned(),
                    expected: *expected,
                },
                Bad::Value(value) => Violation::NotInValues {
                    field: field.clone(),
                    value: (*value).to_owned(),
                },
                Bad::Several(count) => Violation::SeveralValues {
                    field: field.clone(),
                    count: *count,
                },
            })
            .collect();
        let reader = Reader::open(&index).expect("reader");
        assert_eq!(
            reader.violations(path).expect("violations"),
            expected,
            "{context}"
        );
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.1 = None;
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_kind_coerces_the_literal_as_written_however_and_whenever_it_arrives() {
    let cases = cases();
    for type_first in [true, false] {
        let vault = Vault::new(if type_first { "after" } else { "before" });
        if type_first {
            vault.save("t.md", TYPE_NOTE);
        }
        let notes: Vec<(String, String, usize)> = cases
            .iter()
            .enumerate()
            .flat_map(|(i, (field, written, _, _))| {
                [
                    (
                        format!("f{i}.md"),
                        format!("---\ntype: t\n{field}: {written}\n---\n"),
                        i,
                    ),
                    (
                        format!("i{i}.md"),
                        format!("---\ntype: t\n---\n{field}:: {written}\n"),
                        i,
                    ),
                ]
            })
            .collect();
        for (path, content, _) in &notes {
            vault.save(path, content);
        }
        if !type_first {
            vault.save("t.md", TYPE_NOTE);
        }
        for (path, _, i) in &notes {
            let context = format!("{path}, type note first: {type_first}");
            vault.check(path, &cases[*i], &context);
        }
    }
}
