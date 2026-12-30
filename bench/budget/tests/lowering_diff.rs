//! ADR-0022 Amendment 2, task #297: the lowered statement and the one without it
//! return the same rows, every column, in the same order (NFR-PRF-05, US-11,
//! ADR-0010). The two lowerings are the link count over `links` alone and the split of
//! field joins into early and late.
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

/// Every shape the two lowerings touch. `{folder}`, `{hub}` and `{type}` are filled per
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
    // Tags, in every place they stand (task #343, ADR-0022 Amendment 5; cases of #344).
    "from #t select title, status",
    "from #t or #u select title, status sort status",
    "from #t or folder:\"f\" select title, status",
    "from #t and folder:\"g\" select title",
    "from not #t select title, status",
    "from #t where status = \"active\" select title",
    "from #permanent select title, status",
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
            Param::Link { target, .. } => vault
                .conn
                .query_row(
                    "SELECT id FROM notes WHERE path = ?1 || '.md'",
                    [target],
                    |r| r.get(0),
                )
                .map(Value::Integer)
                .expect("the hub"),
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
    assert!(general.plan.rollups.iter().all(|r| !r.links_only), "{text}");
    assert!(!general.plan.per_note, "{text}");
    assert_eq!(lowered.columns, general.columns, "{text}");
    let (new, old) = (rows(vault, &lowered), rows(vault, &general));
    assert_eq!(new.len(), old.len(), "{text}");
    if let Some(at) = (0..new.len()).find(|&i| new[i] != old[i]) {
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
             GROUP BY l.dst_note ORDER BY count(*) DESC, l.dst_note LIMIT 2 OFFSET 20);
         INSERT INTO links (src_note, dst_path, dst_fold, kind)
           SELECT id, 't', CASE id % 3 WHEN 0 THEN 't' WHEN 1 THEN 't/sub' ELSE 'tx' END, 'tag'
             FROM notes WHERE kind = 'note' AND id % 5 = 0;",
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
            "---\ntype: project\nstatus: active\ndue: 2026-01-02\nowner: Ada\n---\n\
             [[f/b]] [[f/b]] [[f/a]] [[paired.pdf]] [[paired.pdf.md]] [[lone.pdf]] \
             [[Nobody]] #t\n- [ ] one [due:: 2026-03-02]\n- [ ] two [due:: 2026-03-07]\n- [x] three\n",
        ),
        (
            "f/b.md",
            "---\ntype: project\nstatus: Active\nowner: ada\n---\n[[f/a]] [[paired.pdf]]\n\
             - [ ] four\n",
        ),
        (
            "f/c.md",
            "status:: done\npriority:: 2\n[[f/a]] [[f/b]]\n- [x] five\n",
        ),
        ("f/d.md", "[[paired.pdf.md]] [[f/c]]\n- [ ] six\n"),
        ("paired.pdf", "%PDF"),
        (
            "paired.pdf.md",
            // Its tasks are listed under the asset's path.
            "---\nstatus: active\n---\n[[f/a]] [[paired.pdf]]\n- [ ] seven\n- [x] eight\n",
        ),
        ("lone.pdf", "%PDF"),
        // A subtag, a tag that only starts alike, another case, the frontmatter one,
        // and links named like the tag, which are not tags.
        ("g/sub.md", "#t/sub\n"),
        ("g/alike.md", "#tx #u\n"),
        ("g/case.md", "---\nstatus: active\n---\n#T #t\n"),
        ("g/front.md", "---\ntags: [t]\n---\n"),
        ("g/linked.md", "[[t]] [[t/sub]]\n"),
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
    let tagged: Vec<String> = same(&built, "from #t select file.path sort file.path")
        .0
        .iter()
        .map(|r| match &r[4] {
            Value::Text(path) => path.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        tagged,
        ["f/a.md", "g/case.md", "g/front.md", "g/sub.md"],
        "from #t"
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
    for query in QUERIES {
        same(&built, &fill(query));
    }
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
        for query in QUERIES {
            let text = filled(query, &folder, &hub, "project");
            let (rows, _) = same(&built, &text);
            println!("{:6} rows  disturbed {disturbed}  {text}", rows.len());
        }
    }
}
