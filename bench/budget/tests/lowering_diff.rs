//! ADR-0022 Amendments 2 and 3, tasks #297 and #332: the lowered statement and the one
//! without the lowerings return the same rows, every column, in the same order, reals
//! bit for bit (NFR-PRF-05, US-11, ADR-0010). The lowerings are the link count over
//! `links` alone, the split of field joins into early and late, and the grouped pass
//! for rollups that run before the limit.
//!
//! The small fixtures run with the workspace tests. The benchmark vault, and its tagged
//! variant (task #347, `budget::tag_overlay`), run on demand:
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
    // Amendment 4 decision 5: a filter that a missing field satisfies, and a filter on
    // the value's own field.
    "rollup({d}[status != \"active\"].est, sum)",
    "rollup({d}[status != \"active\"].title, max)",
    "rollup({d}[est > 0.1].est, sum)",
    "rollup({d}[est != 0.2].est, avg)",
    "rollup({d}[est != 0.2].est, count)",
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
    // An early rollup and an early field of the task's note: `base` joins `nf` and the
    // grouped pass reads `base`, so it is copied out (Amendment 6).
    "from tasks let a = rollup(out.est, sum) select text, a, note.status \
     sort note.status desc, a",
    "from tasks where not done and note.status != \"done\" let a = rollup(in.est, sum) \
     select text, note.status, a sort a desc, note.status",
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
    // Task #338: the notes drive. Done tasks, both directions, and task conditions.
    "from tasks where done select text, note.status sort note.status desc",
    "from tasks where not done and text != \"one\" select text, note.status sort note.status",
    "from tasks where not done and text = \"seven\" select text, note.status sort note.status",
    "from tasks where due = 1999-01-01 select text, note.status sort note.status",
    "from tasks where done and text = \"eight\" select text, note.status sort note.status",
    "from tasks where due >= 2026-03-01 and due < 2026-03-08 select text, due, note.status \
     sort note.status, due",
    "from tasks where due != 2026-03-02 and contains(text, \"o\") select text, note.status \
     sort note.status",
    "from tasks where not done and due >= 2026-03-01 and note.status = \"active\" \
     select text, note.status sort note.status",
    "from tasks where text = \"seven\" or note.status = \"done\" select text, note.status \
     sort note.status",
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

/// Amendment 4 decision 5: the value's `CROSS JOIN` leaves the neighbours to lead `nv`,
/// for `in` and `out`, and no value index is read, with `<value> IS NOT NULL` there.
fn assert_neighbours_lead(vault: &Vaulted, folder: &str) {
    for direction in ["out", "in"] {
        for aggregate in ["sum", "max"] {
            let text = format!(
                "from folder:\"{folder}\" let n = rollup({direction}.est, {aggregate}) \
                 select title, n sort n desc"
            );
            let (_, lowered) = same(vault, &text);
            assert_no_value_index(vault, &lowered);
            let plan = plan_of(vault, &lowered);
            let nv = plan
                .iter()
                .find(|(_, _, step)| step == "MATERIALIZE nv1")
                .unwrap_or_else(|| panic!("{text}: no nv1 in {plan:#?}"));
            // The outer loop of `nv1` is the first scan or search directly under it.
            let first = plan
                .iter()
                .filter(|(_, parent, _)| *parent == nv.0)
                .map(|(_, _, step)| step.as_str())
                .find(|step| step.starts_with("SCAN ") || step.starts_with("SEARCH "));
            assert_eq!(first, Some("SCAN t"), "{text}: {plan:#?}");
        }
    }
}

/// The plan's lines as `(id, parent, detail)`.
fn plan_of(vault: &Vaulted, compiled: &Compiled) -> Vec<(i64, i64, String)> {
    let mut statement = vault
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", compiled.sql))
        .expect("plan");
    let mut cursor = statement.raw_query();
    let mut out = Vec::new();
    while let Some(row) = cursor.next().expect("row") {
        out.push((
            row.get(0).expect("id"),
            row.get(1).expect("parent"),
            row.get(3).expect("detail"),
        ));
    }
    out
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
             [[Nobody]] #t\n- [ ] one [due:: 2026-03-02] [est:: 0.1]\n\
             - [ ] two [due:: 2026-03-07] [est:: 0.2]\n- [x] three [est:: 0.3]\n",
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
        ("f/d.md", "[[paired.pdf.md]] [[f/c]] [[g/f]]\n- [ ] six\n"),
        // Its `est` does not coerce to the declared number.
        ("g/f.md", "---\nest: lots\n---\n[[f/a]]\n"),
        ("paired.pdf", "%PDF"),
        (
            "paired.pdf.md",
            // Its tasks are listed under the asset's path.
            "---\nstatus: active\nest: 0.7\n---\n[[f/a]] [[paired.pdf]]\n- [ ] seven\n- [x] eight\n",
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
        expected(&[("f/a.md", 3), ("f/b.md", 2), ("f/c.md", 2), ("f/d.md", 3)])
    );
    assert_eq!(
        count(inward),
        expected(&[("f/a.md", 4), ("f/b.md", 2), ("f/c.md", 1), ("f/d.md", 0)])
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
    // The rows are the same whether `base` is copied out or not, so only the SQL says
    // (ADR-0022 Amendment 6, *The grouped pass*).
    for (query, base) in [
        (
            "from tasks select text, note.status sort note.status",
            "base AS NOT MATERIALIZED (",
        ),
        (
            "from tasks let a = rollup(out, count) select text, note.status, a sort note.status, a",
            "base AS NOT MATERIALIZED (",
        ),
        (
            "from tasks let a = rollup(out.est, sum) select text, note.status, a sort note.status, a",
            "base AS MATERIALIZED (",
        ),
    ] {
        let (_, lowered) = same(&built, query);
        assert!(
            lowered.plan.per_note || base == "base AS MATERIALIZED (",
            "{query}"
        );
        assert!(lowered.sql.contains(base), "{query}: {}", lowered.sql);
    }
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
    assert_eq!(count(inward)[0].1, 4);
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
        assert_neighbours_lead(&built, &folder);
        println!("disturbed {disturbed}: {compared} queries, {early} with a grouped pass");
    }
}

/// Tag sources (task #347; NFR-PRF-05, FR-STR-06): every place a tag can stand, the
/// sources `or` can join to it, and `not`. `{tag}` is a tag with subtags.
const TAG_QUERIES: &[&str] = &[
    "from #{tag} select title, status",
    "from #{tag}/sub select title, status",
    "from #absent select title, status",
    "from not #{tag} select title, status",
    "from #{tag} where status = \"active\" select title",
    "from #{tag} where due = 2026-03-05 select title, status",
    "from #{tag} and folder:\"{folder}\" select title",
    "from #{tag} or type:{type} select title, status sort status",
    "from #{tag} or backlinks([[{hub}]]) select title, status",
    "from #{tag} or outlinks([[{hub}]]) select title",
    "from #{tag} or folder:\"{folder}\" select title, status",
    "from #{tag} or #permanent or type:{type} select title, status",
    "from type:{type} and not #{tag} select title, status",
    "from tasks in #{tag} select text, note.title sort note.title",
    "from tasks in not #{tag} where not done select text, note.title",
    "from tasks where not done and note.file.tags has #{tag} select text, due sort due",
    "from notes where file.tags has #{tag} select title, file.tags",
    // Task #349: the tags of an `or` are looked for together, each in the body and in
    // the frontmatter.
    "from #hotel or #{tag}/sub or #absent select title",
    "from not (#hotel or #{tag}/sub) select title",
    "from (#hotel or #{tag}/sub) and folder:\"{folder}\" select title",
    "from #hot-x or folder:\"{folder}\" or #{tag} select title",
    "from tasks in #hotel or #{tag} select text",
    // Task #349: tag conditions on the note of a task.
    "from tasks where note.file.tags has #{tag} select text",
    "from tasks where done and note.file.tags has #{tag} select text, note.title \
     sort note.title",
    "from tasks where not note.file.tags has #{tag} and not done select text",
    "from tasks where not done and (note.file.tags has #hotel or note.file.tags has #{tag}) \
     select text, due sort due",
    "from tasks where note.file.tags has #{tag} and text != \"one\" select text",
    "from #{tag} and #permanent select title",
    "from #{tag} and #hotel select title",
    "from tasks in #{tag} and #{tag}/sub select text",
    "from tasks in #{tag} where note.file.tags has #permanent select text",
    // Task #349: each kind of `in` source beside a tag of the note.
    "from tasks in notes where note.file.tags has #{tag} select text",
    "from tasks in not type:{type} where note.file.tags has #{tag} select text",
    "from tasks in #{tag} where note.file.tags has #{tag} select text",
    "from tasks in #{tag} or type:{type} where note.file.tags has #{tag} select text",
    "from tasks in type:{type} where note.file.tags has #{tag} select text",
    "from tasks in folder:\"{folder}\" where note.file.tags has #{tag} select text",
    "from tasks in backlinks([[{hub}]]) where note.file.tags has #{tag} select text",
    "from tasks in outlinks([[{hub}]]) where note.file.tags has #{tag} select text",
    "from tasks in #{tag} and type:{type} where note.file.tags has #{tag} select text",
];

/// The `file.path` of every row of a source.
fn paths(vault: &Vaulted, source: &str) -> std::collections::BTreeSet<String> {
    let (rows, _) = same(vault, &format!("from {source} select file.path"));
    rows.iter()
        .map(|r| match &r[4] {
            Value::Text(path) => path.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// What `or` and `not` must do with a tag, whatever the tag matches.
fn set_algebra(vault: &Vaulted, tag: &str, hub: &str, folder: &str) {
    let tagged = paths(vault, &format!("#{tag}"));
    assert!(!tagged.is_empty(), "#{tag} matches nothing");
    for other in [
        "type:project".to_owned(),
        format!("backlinks([[{hub}]])"),
        format!("folder:\"{folder}\""),
    ] {
        let union: std::collections::BTreeSet<String> =
            tagged.union(&paths(vault, &other)).cloned().collect();
        assert_eq!(
            paths(vault, &format!("#{tag} or {other}")),
            union,
            "{other}"
        );
    }
    let not = paths(vault, &format!("not #{tag}"));
    assert!(tagged.is_disjoint(&not), "#{tag}");
    let all = paths(vault, &format!("#{tag} or not #{tag}"));
    assert_eq!(
        tagged
            .union(&not)
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        all
    );
}

#[test]
fn the_two_statements_agree_on_tag_sources() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    let fifty: String = (0..50).map(|i| format!("#many-{i} ")).collect();
    let two_hundred: String = (0..200).map(|i| format!("#many-{i} ")).collect();
    let (fifty, two_hundred) = (format!("#hot {fifty}\n"), format!("{two_hundred}#hot\n"));
    // Many tasks in one note, few of them open.
    let many: String = (0..60)
        .map(|i| format!("- [{}] task {i}\n", if i % 20 == 0 { " " } else { "x" }))
        .collect();
    let many = format!("#hot\n{many}");
    let files: &[(&str, &str)] = &[
        ("g/many.md", &many),
        (
            "_types/project.md",
            "---\ntype: type\nname: project\nfields:\n  - name: status\n    type: text\n  \
             - name: due\n    type: date\n---\n",
        ),
        // The tag's place.
        ("f/inline.md", "#hot\n"),
        ("f/front.md", "---\ntags: [hot]\nstatus: active\n---\n"),
        ("f/both.md", "---\ntags:\n  - Hot\n---\n#hot #Hot #hot\n"),
        ("f/task.md", "- [ ] one #hot\n- [x] two\n"),
        // Capitals only, so that each arm has to fold.
        ("f/capital.md", "#Hot\n"),
        ("f/capital-front.md", "---\ntags: [Hot]\n---\n"),
        ("paired.pdf", "%PDF"),
        ("paired.pdf.md", "#hot\n- [ ] three\n"),
        ("lone.pdf", "%PDF"),
        ("lone.pdf.md", "---\ntags: [hot/sub]\n---\n"),
        // The edges of the subtag range.
        ("g/sub.md", "#hot/sub\n- [ ] four\n"),
        ("g/deeper.md", "#hot/sub/x\n"),
        ("g/near.md", "#hot-x #hotel #hot0\n- [ ] five\n"),
        // Not tags.
        ("hot.md", "A note named as the tag is.\n"),
        (
            "g/links.md",
            "[[hot]] [[nowhere/hot]] [[hot/sub]] `#hot`\n\n```\n#hot\n```\n",
        ),
        // Linked, typed and tagged in every mix.
        (
            "g/project.md",
            "---\ntype: project\ndue: 2026-03-05\n---\n[[f/inline]] #permanent\n",
        ),
        (
            "g/tagged-project.md",
            "---\ntype: project\ndue: 2026-03-05\n---\n#hot [[g/links]]\n- [ ] six\n",
        ),
        ("g/fifty.md", &fifty),
        ("g/two-hundred.md", &two_hundred),
    ];
    for (path, text) in files {
        let full = vault.path().join(path);
        std::fs::create_dir_all(full.parent().expect("parent")).expect("dirs");
        std::fs::write(full, text).expect("write");
    }
    let built = indexed(vault.path(), index.path());
    let fill = |query: &str| filled(query, "g", "f/inline", "project").replace("{tag}", "hot");
    // Written by hand from the fixture: both statements share the tag condition, so
    // comparing them cannot see a fault in it.
    let under_hot = ["g/deeper.md", "g/sub.md", "lone.pdf"];
    let hot = [
        "f/both.md",
        "f/capital-front.md",
        "f/capital.md",
        "f/front.md",
        "f/inline.md",
        "f/task.md",
        "g/deeper.md",
        "g/fifty.md",
        "g/many.md",
        "g/sub.md",
        "g/tagged-project.md",
        "g/two-hundred.md",
        "lone.pdf",
        "paired.pdf",
    ];
    let not_hot = [
        "_types/project.md",
        "g/links.md",
        "g/near.md",
        "g/project.md",
        "hot.md",
    ];
    let set = |of: &[&str]| -> std::collections::BTreeSet<String> {
        of.iter().map(|p| (*p).to_owned()).collect()
    };
    let check = |target_deleted: bool| {
        let mut without = set(&not_hot);
        if target_deleted {
            without.remove("hot.md");
        }
        assert_eq!(paths(&built, "#hot"), set(&hot));
        assert_eq!(paths(&built, "#HOT"), set(&hot));
        assert_eq!(paths(&built, "#hot/sub"), set(&under_hot));
        assert_eq!(paths(&built, "not #hot"), without);
        for query in TAG_QUERIES {
            let (every, _) = same(&built, &fill(query));
            for cap in SMALL_CAPS {
                let (rows, _) = same_capped(&built, &fill(query), cap);
                let kept = every.len().min(cap as usize + 1);
                assert_eq!(rows, every[..kept], "cap {cap}: {query}");
            }
        }
        set_algebra(&built, "hot", "f/inline", "g");
    };
    check(false);
    // `[[hot]]` was resolved; without its target it is an unresolved link named as the
    // tag is.
    built
        .conn
        .execute_batch("DELETE FROM notes WHERE path = 'hot.md'")
        .expect("delete");
    check(true);
}

/// The `tags` field's edges (ADR-0022 Amendment 6): case, a letter outside ASCII, and
/// each end of the subtag range. The expected rows are written by hand, since both
/// statements share the tag condition.
#[test]
fn a_frontmatter_tag_matches_it_and_its_subtags_only() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    for (name, tag) in [
        ("exact", "edge"),
        ("capitals", "EDGE"),
        ("slash", "edge/"),
        ("sub", "edge/a"),
        ("sub-capitals", "Edge/A"),
        ("zero", "edge0"),
        ("hyphen", "edge-x"),
        ("longer", "edgex"),
        ("shorter", "edg"),
        ("umlaut", "\u{dc}ber"),
        ("umlaut-sub", "\u{dc}BER/x"),
        ("umlaut-small", "\u{fc}ber"),
    ] {
        let text = format!("---\ntags: [\"{tag}\"]\n---\n- [ ] one\n");
        std::fs::write(vault.path().join(format!("{name}.md")), text).expect("write");
    }
    let built = indexed(vault.path(), index.path());
    for (tag, expected) in [
        (
            "edge",
            &["capitals", "exact", "slash", "sub", "sub-capitals"][..],
        ),
        ("EdGe/a", &["sub", "sub-capitals"]),
        ("\u{dc}ber", &["umlaut", "umlaut-sub"]),
        ("\u{fc}ber", &["umlaut-small"]),
    ] {
        let expected: std::collections::BTreeSet<String> =
            expected.iter().map(|n| format!("{n}.md")).collect();
        for source in [
            format!("#{tag}"),
            format!("#{tag} or #absent"),
            format!("notes and #{tag}"),
        ] {
            assert_eq!(paths(&built, &source), expected, "{source}");
        }
        let (rows, _) = same(
            &built,
            &format!("from tasks where note.file.tags has #{tag} select note.file.path"),
        );
        assert_eq!(rows.len(), expected.len(), "#{tag} on tasks");
    }
}

/// The fixture cases of ADR-0022 Amendment 5 hold on the tagged variant.
fn holds_the_cases(conn: &Connection) {
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    let notes = count("SELECT count(*) FROM notes WHERE kind = 'note'");
    let with = |tag: &str| {
        count(&format!(
            "SELECT count(DISTINCT src_note) FROM links WHERE kind = 'tag' AND dst_fold = '{tag}'"
        ))
    };
    assert!(with("hot") * 2 >= notes, "{} of {notes}", with("hot"));
    assert!((400..600).contains(&with("seldom")), "{}", with("seldom"));
    assert_eq!(with("absent"), 0);
    for tag in ["hot/sub", "hot/sub/x", "hot-x", "hotel", "hot0"] {
        assert!(with(tag) > 50, "{tag}");
    }
    let unresolved = count("SELECT count(*) FROM links WHERE dst_note IS NULL AND kind <> 'tag'");
    let links = count("SELECT count(*) FROM links");
    assert!(unresolved * 6 >= links, "{unresolved} of {links}");
    for (what, sql) in [
        (
            "#Hot beside #hot",
            "SELECT count(*) FROM links a JOIN links b ON b.src_note = a.src_note
              AND b.kind = 'tag' AND b.dst_path = 'hot'
              WHERE a.kind = 'tag' AND a.dst_path = 'Hot'",
        ),
        (
            "frontmatter only",
            "SELECT count(*) FROM fields f WHERE key = 'tags' AND val_text = 'hot' AND NOT EXISTS
              (SELECT 1 FROM links l WHERE l.src_note = f.note_id AND l.kind = 'tag'
                 AND l.dst_fold = 'hot')",
        ),
        (
            "frontmatter and inline",
            "SELECT count(*) FROM fields f JOIN links l ON l.src_note = f.note_id
              WHERE f.key = 'tags' AND f.val_text = 'hot' AND l.kind = 'tag' AND l.dst_fold = 'hot'",
        ),
        (
            "twice in one note",
            "SELECT count(*) FROM (SELECT src_note FROM links
              WHERE kind = 'tag' AND dst_path = 'hot' GROUP BY src_note HAVING count(*) > 1)",
        ),
        (
            "[[hot]], unresolved",
            "SELECT count(*) FROM links
              WHERE kind = 'wiki' AND dst_path = 'hot' AND dst_note IS NULL",
        ),
        (
            "[[hot/sub]]",
            "SELECT count(*) FROM links WHERE kind = 'wiki' AND dst_path = 'hot/sub'",
        ),
        (
            "#hot in a code span",
            "SELECT count(*) FROM blocks WHERE kind = 'para' AND text LIKE 'Write %#hot% for it.%'",
        ),
        (
            "#hot in a code fence",
            "SELECT count(*) FROM blocks
              WHERE kind = 'code' AND trim(text, char(10) || char(13)) = '#hot'",
        ),
        (
            "on a task line",
            "SELECT count(*) FROM tasks WHERE text LIKE '%#hot%'",
        ),
        (
            "in a sidecar",
            "SELECT count(*) FROM links l JOIN notes n ON n.sidecar_path IS NULL
              AND n.id = l.src_note WHERE l.kind = 'tag' AND n.path LIKE 'assets/%.md'",
        ),
    ] {
        assert!(count(sql) > 0, "{what}");
    }
    let from_code = count(
        "SELECT count(*) FROM links l JOIN blocks b ON b.id = l.src_block
          WHERE l.kind = 'tag' AND b.kind = 'code'",
    );
    assert_eq!(from_code, 0, "a tag read from code");
    for (path, tags) in [("overlay/fifty.md", 50), ("overlay/two-hundred.md", 200)] {
        let held = count(&format!(
            "SELECT count(*) FROM links l JOIN notes n ON n.id = l.src_note
              WHERE l.kind = 'tag' AND n.path = '{path}'"
        ));
        assert_eq!(held, tags, "{path}");
    }
}

#[test]
#[ignore = "builds and indexes the tagged 20k variant; run it with --release"]
fn the_two_statements_agree_over_the_tagged_variant() {
    let vault = budget::ensure_vault("20k").expect("vault");
    let index = tempfile::tempdir().expect("index");
    budget::tag_overlay::rebuild_20k(&vault.path, index.path()).expect("tagged variant");
    let conn = schema::open(&index_path(index.path())).expect("open");
    let registry = Registry::load(&conn).expect("registry");
    let built = Vaulted { conn, registry };
    holds_the_cases(&built.conn);
    let one = |sql: &str| -> String { built.conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    let folder = one("SELECT substr(path, 1, instr(path, '/') - 1) FROM notes
          WHERE instr(path, '/') > 1 GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1");
    let hub = one("SELECT substr(n.path, 1, length(n.path) - 3) FROM links l
           JOIN notes n ON n.id = l.dst_note WHERE n.path LIKE '%.md'
          GROUP BY n.id ORDER BY count(DISTINCT l.src_note) DESC, n.path LIMIT 1");
    for query in TAG_QUERIES {
        let text = filled(query, &folder, &hub, "project").replace("{tag}", "hot");
        let (rows, _) = same(&built, &text);
        println!("{:6} rows  tagged  {text}", rows.len());
    }
}
