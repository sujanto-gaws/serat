//! A frontmatter value that cannot be read gives no property, and the note says so
//! (#379; FR-STR-01, FR-STR-05, US-09). Here because the real parser and the index meet
//! here.

#![allow(clippy::disallowed_methods)] // A test writes its own fixtures.

use std::fs;

use rusqlite::Connection;
use serat_core::{RefusalReason, Violation};
use serat_index::{Reader, TypeCheck, index_path, rebuild};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

fn unreadable(field: &str, reason: RefusalReason) -> Violation {
    Violation::Unreadable {
        field: field.to_owned(),
        reason,
    }
}

#[test]
fn a_refused_value_is_kept_as_refused_and_warned_of_in_place_of_missing() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    let write = |path: &str, text: &str| fs::write(vault.path().join(path), text).expect("write");
    write(
        "project.md",
        "---\ntype: type\nname: project\nfields:\n  - name: due\n    type: date\n    \
         required: true\n  - name: people\n    items: text\n    type: list\n  - name: owner\n    \
         type: text\n    required: true\n---\n",
    );
    write(
        "a.md",
        "---\ntype: project\ndue:2026-01-01\npeople:\n  - [[Ann]]\nowner: me\n  and you\n\
         a b: 1\n\"q\": 2\n---\nowner:: inline\n",
    );
    write("b.md", "---\ntype: |\n  project\n---\n");
    let source = Vault::open(vault.path()).expect("open");
    rebuild(&source, &CommonMarkParser, vault.path(), index.path()).expect("rebuild");
    let db = index_path(index.path());
    let reader = Reader::open(&db).expect("reader");

    let conn = Connection::open(&db).expect("open");
    let rows = |sql: &str| -> Vec<String> {
        conn.prepare(sql)
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    assert_eq!(
        rows(
            "SELECT n.path || ' ' || r.key || ' ' || r.reason FROM fields_refused r
               JOIN notes n ON n.id = r.note_id ORDER BY 1"
        ),
        [
            "a.md due syntax",
            "a.md owner continued",
            "a.md people unquoted_link",
            "a.md q syntax",
            "b.md type block_text",
        ]
    );
    assert_eq!(
        rows(
            "SELECT f.key || ' ' || f.source FROM fields f JOIN notes n ON n.id = f.note_id
              WHERE n.path = 'a.md' ORDER BY 1"
        ),
        ["owner inline", "type frontmatter"]
    );

    let check = reader.note_check("a.md").expect("check").expect("note");
    assert_eq!(check.check, TypeCheck::Checked);
    assert_eq!(
        check.warnings,
        [
            unreadable("due", RefusalReason::Syntax),
            unreadable("people", RefusalReason::UnquotedLink),
            // The inline value is there, so nothing is missing; the frontmatter's is
            // still reported.
            unreadable("owner", RefusalReason::Continued),
        ]
    );
    let check = reader.note_check("b.md").expect("check").expect("note");
    assert_eq!(check.type_name, None);
    assert_eq!(check.check, TypeCheck::Undeclared);
    assert_eq!(
        check.warnings,
        [unreadable("type", RefusalReason::BlockText)]
    );
}
