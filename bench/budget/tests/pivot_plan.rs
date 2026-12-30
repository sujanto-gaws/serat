//! The lookup of a pivot's governing row reads `ix_fields_note_key` as a **covering**
//! index (task #343; NFR-PRF-05, FR-STR-06; ADR-0003, ADR-0022 Amendment 4 decision 1),
//! so that a later column in that subquery cannot undo this unseen.
//!
//! The statements are the ones serat-sq compiles, for gated shapes of `p2-query`,
//! explained on an empty index before and after `ANALYZE` on a small one.

use rusqlite::{Connection, types::Value};
use serat_core::{SchemaProvider, TypeSpec};
use serat_index::schema;
use serat_sq::{Context, compile};

struct NoTypes;

impl SchemaProvider for NoTypes {
    fn type_spec(&self, _: &str) -> Option<&TypeSpec> {
        None
    }
    fn spec_hash(&self, _: &str) -> Option<&str> {
        None
    }
    fn type_specs(&self) -> Vec<&TypeSpec> {
        Vec::new()
    }
}

/// Gated shapes: pivots shown, sorted, filtered and grouped on, over notes and tasks,
/// and one read from the linked note inside a rollup.
const QUERIES: &[&str] = &[
    "from notes where type = \"project\" select title, status, owner, due, est",
    "from notes where status = \"active\" select title, status sort title",
    "from notes select title, est sort est desc",
    "from #permanent select title, status",
    "from notes group by text(status) select text(status), count()",
    "from tasks where not done select text, note.title, text(note.status) sort text(note.status)",
    "from folder:\"notes\" let n = rollup(out[status != \"done\"], count) select title, n sort n desc",
];

/// Notes with each field and links between them, so that `ANALYZE` has something to count.
const ROWS: &str = "
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
    INSERT INTO notes(id, path, type, kind, mtime, size, hash, local)
      SELECT i, 'notes/' || i || '.md', iif(i % 10 = 0, 'project', NULL), 'note', 0, 0, 'h', 1
        FROM n;
    INSERT INTO fields(note_id, key, val_text, lit_kind, source, byte_start, byte_end, on_task)
      SELECT n.id, k.column1, 'v', 'text', 'frontmatter', 0, 1, 0
        FROM notes n, (VALUES ('status'), ('owner'), ('due'), ('est')) AS k;
    INSERT INTO links(src_note, dst_note, dst_path, dst_fold, kind)
      SELECT id, id % 300 + 1, 'x', 'x', 'wiki' FROM notes;
";

fn plan(conn: &Connection, text: &str) -> Vec<String> {
    let context = Context {
        schema: &NoTypes,
        stale: &[],
        today: "2026-03-01",
        this_note: None,
        row_cap: 500,
    };
    let compiled = compile(text, &context).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    let mut statement = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .expect(text);
    let values = vec![Value::Integer(1); statement.parameter_count()];
    let rows = statement
        .query_map(rusqlite::params_from_iter(values), |r| r.get(3))
        .expect(text);
    rows.map(|r| r.expect("row")).collect()
}

fn check(conn: &Connection) {
    for text in QUERIES {
        let plan = plan(conn, text);
        // `x` is the alias of the subquery that picks the governing row.
        let lookups: Vec<&String> = plan
            .iter()
            .filter(|line| line.starts_with("SEARCH x "))
            .collect();
        assert!(!lookups.is_empty(), "{text}: no pivot lookup in {plan:#?}");
        for line in lookups {
            assert!(
                line.starts_with(
                    "SEARCH x USING COVERING INDEX ix_fields_note_key (note_id=? AND key=?"
                ),
                "{text}: {line}\n{plan:#?}"
            );
        }
    }
}

#[test]
fn every_pivot_finds_its_governing_row_in_a_covering_index() {
    let conn = schema::open_in_memory().expect("open");
    schema::bootstrap(&conn).expect("bootstrap");
    check(&conn);
    conn.execute_batch(ROWS).expect("rows");
    conn.execute_batch("ANALYZE").expect("analyze");
    check(&conn);
}
