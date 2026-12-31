//! A tag is looked up in `ix_links_tag` (tasks #343 and #353; NFR-PRF-05, FR-STR-06;
//! ADR-0022 Amendment 5): the plans of the statements serat-sq compiles, the tags at the
//! boundaries of the subtag range, indexed from real files, and the estimate, which the
//! plan's listing of the index does not move.

use rusqlite::{Connection, types::Value};
use serat_index::{Reader, Registry, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Compiled, Context, Param, compile};

/// A tag alone, under `and`, `or` and `not`, in `file.tags has`, and over tasks.
const QUERIES: &[&str] = &[
    "from #hot select title",
    "from #hot and folder:\"f\" select title",
    "from #hot or #cold select title",
    "from not #hot select title",
    "from notes where file.tags has #hot select title",
    "from #hot where title != \"x\" select title",
    "from tasks where note.file.tags has #hot select text",
];

fn compiled(registry: &Registry, text: &str) -> Compiled {
    let context = Context {
        schema: registry,
        stale: &[],
        today: "2026-03-01",
        this_note: None,
        row_cap: 500,
    };
    compile(text, &context).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

fn run(conn: &Connection, sql: &str, compiled: &Compiled, column: usize) -> Vec<String> {
    let mut statement = conn.prepare(sql).unwrap_or_else(|e| panic!("{e}: {sql}"));
    for (name, param) in &compiled.params {
        let at = statement
            .parameter_index(name)
            .expect("index")
            .expect("named");
        let value = match param {
            Param::Text(text) => Value::Text(text.clone()),
            Param::Num(number) => Value::Real(*number),
            Param::Int(number) => Value::Integer(*number),
            Param::Link { .. } => panic!("no query here links"),
        };
        statement.raw_bind_parameter(at, value).expect("bind");
    }
    let mut cursor = statement.raw_query();
    let mut out = Vec::new();
    while let Some(row) = cursor.next().expect("row") {
        out.push(row.get(column).expect("cell"));
    }
    out
}

/// Each tag lookup searches `ix_links_tag` alone, never a `links` row.
fn check_plans(conn: &Connection, registry: &Registry) {
    for text in QUERIES {
        let query = compiled(registry, text);
        let sql = format!("EXPLAIN QUERY PLAN {}", query.sql);
        let plan = run(conn, &sql, &query, 3);
        // `l` is the alias of the tag lookup in `links`.
        let lookups: Vec<&String> = plan
            .iter()
            .filter(|line| line.starts_with("SEARCH l ") || line.starts_with("SCAN l"))
            .collect();
        assert!(!lookups.is_empty(), "{text}: no tag lookup in {plan:#?}");
        for line in lookups {
            assert!(
                line.starts_with("SEARCH l USING COVERING INDEX ix_links_tag (src_note=?"),
                "{text}: {line}\n{plan:#?}"
            );
        }
    }
}

#[test]
fn every_tag_lookup_is_covered_and_the_range_holds_exactly_the_subtags() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    let files: &[(&str, &str)] = &[
        ("f/exact.md", "#hot\n"),
        ("f/sub.md", "#hot/sub\n"),
        ("f/deeper.md", "#hot/sub/x\n"),
        ("f/upper.md", "#Hot\n"),
        (
            "f/both.md",
            "---\ntags: [hot]\n---\n#hot #hot\n- [ ] on a task #hot\n",
        ),
        ("f/front.md", "---\ntags: [hot/sub]\n---\n- [ ] one\n"),
        // None of these carries the tag.
        ("f/hyphen.md", "#hot-x\n"),
        ("f/longer.md", "#hotel\n"),
        ("f/digit.md", "#hot0\n"),
        ("f/links.md", "[[hot]] [[hot/sub]] [[f/exact]]\n"),
        ("f/code.md", "`#hot`\n\n```\n#hot\n```\n"),
        ("f/cold.md", "#cold\n- [ ] two\n"),
        ("hot.md", "Named like the tag.\n"),
    ];
    for (path, text) in files {
        let full = vault.path().join(path);
        std::fs::create_dir_all(full.parent().expect("parent")).expect("dirs");
        std::fs::write(full, text).expect("write");
    }

    let empty = schema::open_in_memory().expect("open");
    schema::bootstrap(&empty).expect("bootstrap");
    let none = Registry::load(&empty).expect("registry");
    check_plans(&empty, &none);
    empty.execute_batch("ANALYZE").expect("analyze");
    check_plans(&empty, &none);

    let source = serat_vault::Vault::open(vault.path()).expect("open vault");
    rebuild(&source, &CommonMarkParser, vault.path(), index.path()).expect("rebuild");
    let conn = schema::open(&index_path(index.path())).expect("open index");
    let registry = Registry::load(&conn).expect("registry");
    check_plans(&conn, &registry);
    conn.execute_batch("ANALYZE").expect("analyze");
    check_plans(&conn, &registry);

    let paths = |text: &str| {
        let query = compiled(&registry, text);
        // note_id, base_hash, patchable, path.
        let mut found = run(&conn, &query.sql, &query, 3);
        found.sort();
        found
    };
    assert_eq!(
        paths("from #hot select title"),
        [
            "f/both.md",
            "f/deeper.md",
            "f/exact.md",
            "f/front.md",
            "f/sub.md",
            "f/upper.md",
        ]
    );
    assert_eq!(
        paths("from #HOT/sub select title"),
        ["f/deeper.md", "f/front.md", "f/sub.md"]
    );
    assert_eq!(
        paths("from #hot or #cold select title").len(),
        paths("from #hot select title").len() + 1
    );

    // The estimate, and so the cost tier, is that of the plan without the index listed.
    let reader = Reader::open(&index_path(index.path())).expect("reader");
    reader
        .snapshot(|snapshot| {
            let sizes = snapshot.table_sizes()?;
            for text in QUERIES {
                let query = compiled(&registry, text);
                assert!(query.plan.indexes.contains(&"ix_links_tag"), "{text}");
                let mut unlisted = query.plan.clone();
                unlisted.indexes.retain(|i| *i != "ix_links_tag");
                let mut statement = query.statement();
                let listed = snapshot.price(&statement, &sizes)?;
                statement.plan = &unlisted;
                assert_eq!(listed, snapshot.price(&statement, &sizes)?, "{text}");
            }
            Ok(())
        })
        .expect("priced");
}
