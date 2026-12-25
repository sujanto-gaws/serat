//! ADR-0022 Amendments 2 and 3, tasks #297 and #332: the lowered statement and the one
//! without the lowerings return the same rows, every column, in the same order, reals
//! bit for bit (NFR-PRF-05, US-11, ADR-0010). The lowerings are the link count over
//! `links` alone, the split of field joins into early and late, and the grouped pass
//! for rollups that run before the limit.
//!
//! The small fixture runs with the workspace tests. The benchmark vault runs on demand:
//!
//! ```text
//! cargo test --release -p budget --test lowering_diff -- --ignored --nocapture
//! ```

use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;
use serat_core::{SchemaProvider, TypeSpec};
use serat_index::{Registry, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Compiled, Context, Param, compile, compile_general};

/// Every aggregate, filter and attribute a grouped rollup can read; `{d}` is `out`
/// and `in`.
const ROLLUPS: &[&str] = &[
    "rollup({d}.est, sum)",
    "rollup({d}.est, avg)",
    "rollup({d}.est, min)",
    "rollup({d}.est, max)",
    "rollup({d}.est, count)",
    "rollup({d}.status, count)",
    "rollup({d}.status, max)",
    "rollup({d}.title, min)",
    "rollup({d}.file.path, max)",
    "rollup({d}.file.size, sum)",
    "rollup({d}[status = \"active\"], count)",
    "rollup({d}[type = \"project\"].est, sum)",
    "rollup({d}[title != \"x\"].est, sum)",
    "rollup({d}[file.kind = \"asset\"], count)",
    "rollup({d}[file.tags has #t], count)",
    "rollup({d}[type = \"project\" and status = \"active\"].est, sum)",
    "rollup({d}.tasks, count)",
    "rollup({d}.tasks.est, sum)",
    "rollup({d}.tasks.est, avg)",
    "rollup({d}.tasks.est, min)",
    "rollup({d}.tasks.est, max)",
    "rollup({d}.tasks[status != \"done\"].est, sum)",
    "rollup({d}.tasks[note.status = \"active\"].est, sum)",
];

/// The sources each of [`ROLLUPS`] is sorted over: the text before the let and after.
const SOURCES: &[(&str, &str)] = &[
    ("from notes", "select title, r sort r desc"),
    ("from folder:\"{folder}\"", "select title, r sort r"),
    ("from type:{type}", "where r = r select title, r"),
    ("from backlinks([[{hub}]])", "select title, r sort r desc"),
    ("from assets", "select title, r sort r desc"),
    ("from tasks where not done", "select text, r sort r desc"),
];

/// Shapes with more than one rollup, a fold, a let over a rollup or a view.
const GROUPED: &[&str] = &[
    "from notes let a = rollup(out.est, sum) let b = rollup(in.est, avg) select title, a, b \
     sort a desc, b",
    "from notes let a = rollup(out.est, sum) let b = rollup(out.tasks.est, max) \
     let c = rollup(out, count) where a > 0 select title, a, b, c sort c desc, a",
    "from notes let a = rollup(out.est, sum) let twice = a + a where twice >= 0 \
     select title, a, twice sort twice desc",
    "from notes let a = rollup(out.est, sum) let shown = rollup(in.est, sum) \
     select title, a, shown sort a desc",
    "from notes let a = rollup(out.est, sum) group by status select status, sum(a), count()",
    "from notes let a = rollup(in.est, sum) let b = rollup(out.tasks, count) group by status \
     select status, max(a), sum(b)",
    "from tasks let a = rollup(out.est, sum) let b = rollup(in.est, sum) \
     select text, a, b sort b desc",
    "from tasks let a = rollup(in.tasks.est, sum) group by note.status \
     select note.status, sum(a)",
    "from type:{type} let a = rollup(out.est, sum) select title, a sort title \
     as board group by a",
];

/// [`ROLLUPS`] over [`SOURCES`] in both directions, then [`GROUPED`].
fn generated() -> Vec<String> {
    let mut queries = Vec::new();
    for rollup in ROLLUPS {
        for direction in ["out", "in"] {
            let rollup = rollup.replace("{d}", direction);
            for (from, rest) in SOURCES {
                queries.push(format!("{from} let r = {rollup} {rest}"));
            }
        }
    }
    queries.extend(GROUPED.iter().map(|q| (*q).to_owned()));
    queries
}

/// Equality of cells in which two reals are the same only bit for bit.
fn same_cells(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (Value::Real(a), Value::Real(b)) => a.to_bits() == b.to_bits(),
            _ => a == b,
        })
}

/// Every shape the lowerings of Amendment 2 touch. `{folder}`, `{hub}` and `{type}` are filled per
/// vault.
const QUERIES: &[&str] = &[
    // Link counts.
    "from notes let n = rollup(out, count) select title, n sort n desc",
    "from notes let n = rollup(in, count) select title, n sort n desc",
    "from folder:\"{folder}\" let n = rollup(out, count) select title, n sort n desc",
    "from folder:\"{folder}\" let n = rollup(in, count) select title, n sort n desc",
    "from type:{type} let n = rollup(in, count) select title, n sort n desc",
    "from assets let n = rollup(in, count) let m = rollup(out, count) select title, n, m",
    "from notes let n = rollup(in, count) let m = rollup(out, count) where n > m \
     select title, n, m sort m, n",
    "from notes let n = rollup(out, count) select title, n sort title",
    "from backlinks([[{hub}]]) let n = rollup(in, count) select title, n sort n",
    "from tasks where not done let n = rollup(out, count) select text, n sort n desc",
    // Deciding and shown fields.
    "from notes select title, status, due, owner sort due",
    "from notes select title, status, due, owner sort due desc",
    "from notes where status = \"active\" select title, status, owner sort owner",
    "from notes select title, status, due sort status, due desc",
    "from notes let s = status let o = owner select title, s, o, due sort s",
    "from notes let s = status where s != \"done\" select title, s, owner, due sort title",
    "from notes select title, status, owner sort due as board group by status",
    "from notes select title, status, due as calendar on date(due)",
    "from notes select title, status, len(tags), tags sort status",
    "from notes select title, priority sort priority desc",
    "from type:{type} select title, status, owner, due, est sort status",
    // The early fields of a task's note, joined once per note.
    "from tasks where not done select text, note.title, note.status sort note.status",
    "from tasks select text, done, note.status, note.owner sort note.status desc, due",
    "from tasks where not done and note.status = \"active\" select text, note.owner",
    "from tasks where note.status != \"done\" select text, note.due sort note.owner, text",
    "from tasks let s = note.status where not done select text, s, note.owner sort s",
    "from tasks where not done select text, note.status, note.owner as board \
     group by note.status",
    "from tasks group by note.status select note.status, count()",
    "from notes group by status select status, count()",
];

/// More rows than any of the queries returns, so that every row is compared.
const EVERY_ROW: u32 = 1_000_000;

struct Vaulted {
    conn: Connection,
    registry: Registry,
}

fn rows(vault: &Vaulted, compiled: &Compiled) -> Vec<Vec<Value>> {
    let mut statement = vault
        .conn
        .prepare(&compiled.sql)
        .unwrap_or_else(|e| panic!("{e}: {}", compiled.sql));
    for (name, param) in &compiled.params {
        let at = statement
            .parameter_index(name)
            .expect("index")
            .expect("named");
        let value = match param {
            Param::Text(text) => Value::Text(text.clone()),
            Param::Num(number) => Value::Real(*number),
            Param::Int(number) => Value::Integer(*number),
            // A target a conformance query names need not be in this vault.
            Param::Link { target, .. } => vault
                .conn
                .query_row(
                    "SELECT id FROM notes WHERE path = ?1 || '.md'",
                    [target],
                    |r| r.get(0),
                )
                .map_or(Value::Null, Value::Integer),
        };
        statement.raw_bind_parameter(at, value).expect("bind");
    }
    let width = statement.column_count();
    let mut cursor = statement.raw_query();
    let mut out = Vec::new();
    while let Some(row) = cursor.next().expect("row") {
        out.push((0..width).map(|i| row.get(i).expect("cell")).collect());
    }
    out
}

/// The grouped pass reads the neighbours' fields by note: none of these queries has a
/// condition of its own that a value index could serve (review of #332).
fn assert_no_value_index(vault: &Vaulted, compiled: &Compiled) {
    let mut statement = vault
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .expect("plan");
    let mut cursor = statement.raw_query();
    while let Some(row) = cursor.next().expect("row") {
        let step: String = row.get(3).expect("detail");
        assert!(!step.contains("ix_fields_key_"), "{step}: {}", compiled.sql);
    }
}

/// Row caps small enough to cut the fixture's results, inside ties too.
const SMALL_CAPS: [u32; 4] = [1, 2, 3, 7];

/// Both statements of `text`, run and compared. Returns the rows and what was lowered.
fn same(vault: &Vaulted, text: &str) -> (Vec<Vec<Value>>, Compiled) {
    same_capped(vault, text, EVERY_ROW)
}

fn same_capped(vault: &Vaulted, text: &str, row_cap: u32) -> (Vec<Vec<Value>>, Compiled) {
    let context = Context {
        schema: &vault.registry,
        stale: &[],
        today: "2026-03-01",
        this_note: None,
        row_cap,
    };
    let lowered = compile(text, &context).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    let general = compile_general(text, &context).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    assert!(
        general
            .plan
            .rollups
            .iter()
            .all(|r| !r.links_only && !r.grouped),
        "{text}"
    );
    // Before the limit a rollup is a link count or a part of the grouped pass.
    assert!(
        lowered
            .plan
            .rollups
            .iter()
            .all(|r| r.grouped == (!r.after_limit && !r.links_only)),
        "{text}"
    );
    assert!(!general.plan.per_note, "{text}");
    assert_eq!(lowered.columns, general.columns, "{text}");
    let (new, old) = (rows(vault, &lowered), rows(vault, &general));
    assert_eq!(new.len(), old.len(), "{text}");
    if let Some(at) = (0..new.len()).find(|&i| !same_cells(&new[i], &old[i])) {
        panic!("{text}: row {at}\n new {:?}\n old {:?}", new[at], old[at]);
    }
    (new, lowered)
}

fn indexed(vault: &Path, index: &Path) -> Vaulted {
    let source = serat_vault::Vault::open(vault).expect("vault");
    rebuild(&source, &CommonMarkParser, vault, index).expect("rebuild");
    let conn = schema::open(&index_path(index)).expect("open");
    let registry = Registry::load(&conn).expect("registry");
    Vaulted { conn, registry }
}

/// The targets a count must treat alike: an online-only note, and a target deleted
/// after it was linked, whose `dst_note` the foreign key sets to NULL.
fn disturb(conn: &Connection) {
    conn.execute_batch(
        "UPDATE notes SET local = 0, hash = '' WHERE id IN
           (SELECT dst_note FROM links WHERE dst_note IS NOT NULL
             GROUP BY dst_note ORDER BY count(*) DESC, dst_note LIMIT 3 OFFSET 5);
         DELETE FROM notes WHERE id IN
           (SELECT l.dst_note FROM links l JOIN notes n ON n.id = l.dst_note
             WHERE n.kind = 'note' AND n.type IS NULL
             GROUP BY l.dst_note ORDER BY count(*) DESC, l.dst_note LIMIT 2 OFFSET 20);",
    )
    .expect("disturb");
}

fn filled(query: &str, folder: &str, hub: &str, kind: &str) -> String {
    query
        .replace("{folder}", folder)
        .replace("{hub}", hub)
        .replace("{type}", kind)
}

#[test]
fn the_lowered_statement_returns_the_rows_of_the_general_one() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    let files: &[(&str, &str)] = &[
        (
            "_types/project.md",
            "---\ntype: type\nname: project\nfields:\n  - name: status\n    type: text\n  \
             - name: owner\n    type: text\n  - name: due\n    type: date\n  \
             - name: est\n    type: number\n  - name: priority\n    type: number\n  \
             - name: tags\n    type: list\n    items: text\n---\n",
        ),
        // Links one note twice, itself, a paired asset and its sidecar, a lone asset,
        // a note that does not exist, and carries a tag.
        (
            "f/a.md",
            "---\ntype: project\nstatus: active\ndue: 2026-01-02\nowner: Ada\nest: 0.1\n---\n\
             [[f/b]] [[f/b]] [[f/a]] [[paired.pdf]] [[paired.pdf.md]] [[lone.pdf]] \
             [[Nobody]] #t\n- [ ] one [est:: 0.1]\n- [ ] two [est:: 0.2]\n- [x] three [est:: 0.3]\n",
        ),
        (
            "f/b.md",
            "---\ntype: project\nstatus: Active\nowner: ada\nest: 0.2\n---\n[[f/a]] [[paired.pdf]]\n\
             - [ ] four [est:: 0.7]\n",
        ),
        (
            "f/c.md",
            "status:: done\npriority:: 2\nest:: 0.3\n[[f/a]] [[f/b]]\n- [x] five [est:: 0.4]\n",
        ),
        ("f/d.md", "[[paired.pdf.md]] [[f/c]]\n- [ ] six\n"),
        ("paired.pdf", "%PDF"),
        (
            "paired.pdf.md",
            "---\nstatus: active\nest: 0.7\n---\n[[f/a]] [[paired.pdf]]\n",
        ),
        // No link to or from it.
        (
            "g/e.md",
            "---\ntype: project\nstatus: active\n---\n- [ ] alone\n",
        ),
        ("lone.pdf", "%PDF"),
    ];
    for (path, text) in files {
        let full = vault.path().join(path);
        std::fs::create_dir_all(full.parent().expect("parent")).expect("dirs");
        std::fs::write(full, text).expect("write");
    }
    let built = indexed(vault.path(), index.path());
    let count = |query: &str| -> Vec<(String, i64)> {
        let (rows, lowered) = same(&built, query);
        assert!(lowered.plan.rollups.iter().all(|r| r.links_only), "{query}");
        // note_id, base_hash, patchable, path, c1 (path), c2 (count).
        rows.iter()
            .map(|r| match (&r[4], &r[5]) {
                (Value::Text(path), Value::Integer(n)) => (path.clone(), *n),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let expected = |of: &[(&str, i64)]| -> Vec<(String, i64)> {
        of.iter().map(|(p, n)| ((*p).to_owned(), *n)).collect()
    };
    let out = "from folder:\"f\" let n = rollup(out, count) select file.path, n sort file.path";
    let inward = "from folder:\"f\" let n = rollup(in, count) select file.path, n sort file.path";
    // `a` reaches b, the sidecar (once, by two names) and the lone asset.
    assert_eq!(
        count(out),
        expected(&[("f/a.md", 3), ("f/b.md", 2), ("f/c.md", 2), ("f/d.md", 2)])
    );
    assert_eq!(
        count(inward),
        expected(&[("f/a.md", 3), ("f/b.md", 2), ("f/c.md", 1), ("f/d.md", 0)])
    );
    let fill = |query: &str| filled(query, "f", "f/a", "project");
    let mut cut = 0;
    for query in QUERIES {
        let (every, _) = same(&built, &fill(query));
        for cap in SMALL_CAPS {
            let (rows, _) = same_capped(&built, &fill(query), cap);
            // The statement returns one row past the cap, to say it was cut.
            let kept = every.len().min(cap as usize + 1);
            assert_eq!(rows, every[..kept], "cap {cap}: {query}");
            cut += usize::from(kept < every.len());
        }
    }
    assert!(cut > QUERIES.len(), "the small caps cut only {cut} results");
    // The sums add something, so that equal results say something.
    let (sums, _) = same(
        &built,
        "from notes let r = rollup(out.tasks.est, sum) select title, r sort r desc",
    );
    assert!(
        matches!(sums[0].last(), Some(Value::Real(_))) && sums[0].last() != Some(&Value::Real(0.0)),
        "{sums:?}"
    );
    for query in generated() {
        let text = fill(&query);
        let (_, lowered) = same(&built, &text);
        assert_no_value_index(&built, &lowered);
        same_capped(&built, &text, 2);
    }

    // An online-only note keeps its row and counts. A deleted target does not.
    built
        .conn
        .execute_batch("UPDATE notes SET local = 0, hash = '' WHERE path = 'f/c.md'")
        .expect("online-only");
    assert_eq!(count(inward)[0].1, 3);
    built
        .conn
        .execute_batch("DELETE FROM notes WHERE path = 'lone.pdf'")
        .expect("delete");
    assert_eq!(count(out)[0].1, 2);
    for query in QUERIES.iter().map(|q| (*q).to_owned()).chain(generated()) {
        same(&built, &fill(&query));
    }
}

/// The queries of grammar/conformance.md with a grouped rollup that this vault's types
/// accept. All of them run over their own fixture in sq-conformance.
fn conformance(vault: &Vaulted) -> Vec<String> {
    let compiled = reporoot::compiled_root(env!("CARGO_MANIFEST_DIR"));
    let root = reporoot::from_process(&compiled).expect("root");
    let text = std::fs::read_to_string(root.path.join("grammar/conformance.md"))
        .expect("conformance.md")
        .replace("\r\n", "\n");
    // Its `sq` blocks are the queries that run.
    let queries: Vec<&str> = text
        .split("\n```sq\n")
        .skip(1)
        .filter_map(|block| block.split_once("\n```").map(|(query, _)| query))
        .collect();
    assert!(queries.len() > 50, "{} queries read", queries.len());
    let context = Context {
        schema: &vault.registry,
        stale: &[],
        today: "2026-03-01",
        this_note: None,
        row_cap: EVERY_ROW,
    };
    queries
        .into_iter()
        .filter(|q| compile(q, &context).is_ok_and(|c| c.plan.rollups.iter().any(|r| r.grouped)))
        .map(str::to_owned)
        .collect()
}

#[test]
#[ignore = "builds and indexes the 20k benchmark vault; run it with --release"]
fn the_two_statements_agree_over_the_benchmark_vault() {
    let vault = budget::ensure_vault("20k").expect("vault");
    let index = tempfile::tempdir().expect("index");
    let built = indexed(&vault.path, index.path());
    let one = |sql: &str| -> String { built.conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    let folder = one("SELECT substr(path, 1, instr(path, '/') - 1) FROM notes
          WHERE instr(path, '/') > 1 GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1");
    let hub = one("SELECT substr(n.path, 1, length(n.path) - 3) FROM links l
           JOIN notes n ON n.id = l.dst_note WHERE n.path LIKE '%.md'
          GROUP BY n.id ORDER BY count(DISTINCT l.src_note) DESC, n.path LIMIT 1");
    let names: Vec<&str> = built
        .registry
        .type_specs()
        .iter()
        .map(|t: &&TypeSpec| t.name.as_str())
        .collect();
    assert!(names.contains(&"project"), "{names:?}");
    for disturbed in [false, true] {
        if disturbed {
            disturb(&built.conn);
        }
        let queries = QUERIES
            .iter()
            .map(|q| (*q).to_owned())
            .chain(generated())
            .chain(conformance(&built));
        let (mut compared, mut early) = (0, 0);
        for query in queries {
            let text = filled(&query, &folder, &hub, "project");
            let (rows, lowered) = same(&built, &text);
            compared += 1;
            early += usize::from(lowered.plan.rollups.iter().any(|r| r.grouped));
            println!("{:6} rows  disturbed {disturbed}  {text}", rows.len());
        }
        println!("disturbed {disturbed}: {compared} queries, {early} with a grouped pass");
    }
}
