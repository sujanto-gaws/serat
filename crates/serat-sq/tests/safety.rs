//! What must hold for any input: no panic, one statement, bound names only, the
//! limits of lowering.md §8, and the refusal of a type that is being re-coerced.

mod support;

use serat_sq::{Code, Compiled, Context, Diagnostic, Param, SourceRows, compile};
use support::{Registry, placeholders, statements};

fn registry() -> Registry {
    support::registry(&support::repo("grammar/conformance.md"))
}

fn run(schema: &Registry, stale: &[String], query: &str) -> Result<Compiled, Vec<Diagnostic>> {
    compile(
        query,
        &Context {
            schema,
            stale,
            today: "2026-03-01",
            this_note: Some(7),
            row_cap: 500,
        },
    )
}

fn check(query: &str, result: &Result<Compiled, Vec<Diagnostic>>) {
    match result {
        Ok(compiled) => {
            assert_eq!(statements(&compiled.sql), 1, "{query}");
            let bound = compiled.params.iter().map(|(n, _)| n.clone()).collect();
            assert_eq!(placeholders(&compiled.sql), bound, "{query}");
        }
        Err(errors) => {
            assert!(!errors.is_empty(), "{query}");
            for e in errors {
                // Slicing panics unless the range lies on character boundaries.
                let _ = &query[e.span.start..e.span.end];
            }
        }
    }
}

/// xorshift64: repeatable, and no dependency.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).expect("small")
    }
}

const WORDS: &[&str] = &[
    "from",
    "where",
    "let",
    "select",
    "sort",
    "group",
    "by",
    "as",
    "and",
    "or",
    "not",
    "has",
    "in",
    "asc",
    "desc",
    "limit",
    "true",
    "false",
    "this",
    "tasks",
    "notes",
    "assets",
    "type",
    "folder",
    "project",
    "task",
    "status",
    "due",
    "est",
    "lens",
    "file",
    "note",
    "tags",
    "title",
    "x",
    "a",
    "rollup",
    "out",
    "count",
    "sum",
    "max",
    "exists",
    "len",
    "links_to",
    "number",
    "date",
    "today",
    "if",
    "coalesce",
    "concat",
    "contains",
    "board",
    "calendar",
    "table",
    "on",
    "backlinks",
    "(",
    ")",
    "(",
    ")",
    "[",
    "]",
    ",",
    ".",
    ".",
    ":",
    ":",
    "=",
    "=",
    "!=",
    "<",
    ">=",
    "+",
    "-",
    "*",
    "/",
    "\"",
    "\"a\"",
    "'",
    "`",
    "`b`",
    "#",
    "#t",
    "[[",
    "[[a]]",
    "]]",
    "1",
    "0",
    "2.5",
    "3d",
    "1mo",
    "2026-01-01",
    "2026-13-01",
    "//",
    "\\",
    ";",
    "{0}",
    "\0",
    "é",
    "\n",
    " ",
];

#[test]
fn random_token_soup_never_panics() {
    let schema = registry();
    let heads = [
        "",
        "from ",
        "from type:project ",
        "from type:project where ",
        "from tasks select ",
        "from folder:\"f\" let a = ",
        "from type:project let r = rollup(out",
        "from type:project group by owner select ",
    ];
    let mut random = Random(0x5eed);
    for _ in 0..60_000 {
        let mut query = heads[random.below(heads.len())].to_owned();
        for _ in 0..random.below(14) {
            query.push_str(WORDS[random.below(WORDS.len())]);
            if random.below(4) > 0 {
                query.push(' ');
            }
        }
        check(&query, &run(&schema, &[], &query));
    }
}

#[test]
fn every_prefix_of_every_case_is_answered() {
    let doc = support::repo("grammar/conformance.md");
    let schema = support::registry(&doc);
    for case in support::runs(&doc) {
        for (at, _) in case.query.char_indices() {
            check(&case.query[..at], &run(&schema, &[], &case.query[..at]));
        }
    }
}

/// Text from the query reaches the statement only as a parameter (FR-STR-09).
#[test]
fn no_literal_or_name_is_spliced() {
    let schema = registry();
    let query = "from folder:\"zq'f\" or #zqtag where `zq';--` = \"zq';--\" \
                 select `zq';--` as \"zqh\", concat(\"zqc\", title), this.zqthis";
    let compiled = run(&schema, &[], query).expect("compiles");
    assert!(!compiled.sql.contains("zq"), "{}", compiled.sql);
    assert_eq!(statements(&compiled.sql), 1);
    let bound = |text: &str| {
        compiled
            .params
            .iter()
            .any(|(_, p)| matches!(p, Param::Text(t) if t == text))
    };
    assert!(bound("zq';--") && bound("zq'f/"));
}

fn code_of(schema: &Registry, stale: &[&str], query: &str) -> Option<Code> {
    let stale: Vec<String> = stale.iter().map(|s| (*s).to_owned()).collect();
    let result = run(schema, &stale, query);
    check(query, &result);
    result.err().map(|errors| errors[0].code)
}

#[test]
fn a_query_on_a_stale_type_is_refused() {
    let schema = registry();
    let refused = Some(Code::TypesUpdating);
    let stale = ["project"];
    for query in [
        "from type:project",
        "from type:contract or type:project",
        "from not type:project",
        "from type:task let n = rollup(in[type = \"project\"], count) select n",
        // An untyped source consults every type, so any mark refuses it.
        "from folder:\"x\" where status = \"done\"",
        "from notes select this.owner",
    ] {
        assert_eq!(code_of(&schema, &stale, query), refused, "{query}");
    }
    assert_eq!(code_of(&schema, &stale, "from type:contract"), None);
    assert_eq!(code_of(&schema, &stale, "from folder:\"x\""), None);
    // A name no longer declared can still be marked.
    assert_eq!(
        code_of(&schema, &["gone"], "from notes where rating = 1"),
        refused
    );
}

#[test]
fn dependencies_name_what_the_kinds_came_from() {
    let schema = registry();
    let typed = run(&schema, &[], "from type:project where owner = \"a\"").expect("ok");
    assert!(!typed.deps.every_type);
    assert_eq!(
        typed.deps.types,
        [("project".to_owned(), Some("project".to_owned()))]
    );
    let untyped = run(&schema, &[], "from notes where rating = 1 and amount > 2").expect("ok");
    assert!(untyped.deps.every_type);
    assert_eq!(untyped.deps.types.len(), 3);
    let fields: Vec<_> = untyped
        .deps
        .fields
        .iter()
        .map(|(key, kind)| (key.as_str(), kind.map(|k| k.as_str())))
        .collect();
    assert_eq!(fields, [("rating", None), ("amount", Some("Num"))]);
}

#[test]
fn the_plan_says_what_a_query_costs() {
    let schema = registry();
    let plan = |query: &str| run(&schema, &[], query).expect(query).plan;
    let typed = plan("from type:project where status = \"done\" and lens has \"pm\" select owner");
    assert!(!typed.full_scan);
    assert_eq!(
        (
            typed.early_pivots + typed.late_pivots,
            typed.probes,
            typed.row_cap
        ),
        (2, 2, 501)
    );
    assert!(typed.indexes.contains(&"ix_notes_type"));
    assert!(plan("from #x").full_scan);
    assert!(plan("from type:project or #x").full_scan);
    assert!(!plan("from type:project and #x").full_scan);
    assert!(!plan("from tasks where not done").full_scan);
    assert!(plan("from tasks where done").full_scan);
    for (query, indexes) in [
        ("from type:project and #x", vec!["ix_notes_type"]),
        (
            "from type:project or folder:\"f\"",
            vec!["ix_notes_type", "notes(path)"],
        ),
        (
            "from tasks where not done and due < 2026-01-01",
            vec!["ix_tasks_open"],
        ),
    ] {
        let p = plan(query);
        assert!(!p.full_scan, "{query}");
        for index in indexes {
            assert!(p.indexes.contains(&index), "{query}: {:?}", p.indexes);
        }
    }
    assert_eq!(plan("from type:project select lens, file.tags").probes, 3);
    let rolled = plan(
        "from type:project let a = rollup(out, count) let b = rollup(in, count) \
         select a, b sort a limit 3",
    );
    let after: Vec<bool> = rolled.rollups.iter().map(|r| r.after_limit).collect();
    assert_eq!(after, [false, true]);
    assert_eq!((rolled.row_cap, rolled.stages), (3, 2));
}

#[test]
fn the_plan_says_how_to_count_the_source() {
    let schema = registry();
    let rows = |q: &str| run(&schema, &[], q).expect(q).plan.source_rows;
    let folder = || SourceRows::Folder {
        from: "a/b/".to_owned(),
        to: "a/b0".to_owned(),
    };
    let kind = || SourceRows::Type("project".to_owned());
    let link = |name: &str| name.to_owned();
    assert_eq!(rows("from folder:\"a/b/\""), folder());
    assert_eq!(rows("from type:project"), kind());
    assert_eq!(
        rows("from backlinks([[x]])"),
        SourceRows::Backlinks(link(":link1"))
    );
    assert_eq!(
        rows("from outlinks([[x]])"),
        SourceRows::Outlinks(link(":link1"))
    );
    assert_eq!(
        rows("from folder:\"a/b\" and type:project"),
        SourceRows::And(vec![folder(), kind()])
    );
    assert_eq!(
        rows("from folder:\"a/b\" or #x"),
        SourceRows::Or(vec![folder(), SourceRows::All])
    );
    // What a `not` leaves out is not counted, nor what nothing narrows.
    for q in [
        "from not folder:\"a/b\"",
        "from not (type:project or folder:\"a/b\")",
        "from notes",
        "from #x",
        "from folder:\"/\"",
    ] {
        assert_eq!(rows(q), SourceRows::All, "{q}");
    }
}

#[test]
fn only_the_fields_that_decide_the_rows_are_joined_before_the_limit() {
    let schema = registry();
    let compiled = |q: &str| run(&schema, &[], q).expect(q);
    for (q, early, late) in [
        ("from notes select title, status, owner", 0, 2),
        (
            "from notes where title != \"x\" select title, status sort file.name",
            0,
            1,
        ),
        (
            "from notes let n = rollup(out, count) select title, status, n sort n",
            0,
            1,
        ),
        ("from notes let s = status select title, s", 0, 1),
        (
            "from notes let n = rollup(out, count) let s = concat(status, \"-\", owner) \
             select title, n, s",
            0,
            2,
        ),
        ("from tasks where not done select text, note.status", 0, 1),
        ("from notes where status = \"active\" select title", 1, 0),
        ("from notes select title, owner sort status", 1, 1),
        (
            "from notes let s = status where s = \"active\" select title, owner",
            1,
            1,
        ),
        (
            "from notes select title, owner as board group by status",
            1,
            1,
        ),
        ("from notes group by status select status, count()", 1, 0),
        ("from notes select title", 0, 0),
    ] {
        let c = compiled(q);
        let plan = &c.plan;
        assert_eq!((plan.early_pivots, plan.late_pivots), (early, late), "{q}");
        let base = c.sql.find("base AS MATERIALIZED").expect(q);
        let pv = c.sql.find("pv AS MATERIALIZED");
        assert_eq!(pv.is_some(), late > 0, "{q}: {}", c.sql);
        let base_end = c.sql[base..]
            .find("), ")
            .map_or(c.sql.len(), |at| at + base);
        assert_eq!(
            c.sql[base..base_end].matches("LEFT JOIN fields").count(),
            early,
            "{q}: {}",
            c.sql
        );
    }
}

#[test]
fn the_early_fields_of_a_task_query_are_joined_once_per_note() {
    let schema = registry();
    let compiled = |q: &str| run(&schema, &[], q).expect(q);
    let c = compiled("from tasks where not done select text, note.status sort note.status");
    assert!(c.plan.per_note);
    assert!(
        c.sql
            .starts_with("WITH nf AS MATERIALIZED (SELECT t0.note_id"),
        "{}",
        c.sql
    );
    assert!(
        c.sql
            .contains("FROM tasks k WHERE (k.done = 0)) AS t0 LEFT JOIN fields"),
        "{}",
        c.sql
    );
    // The notes drive (task #338), and no row is copied out for each task.
    assert!(c.sql.contains("base AS NOT MATERIALIZED ("), "{}", c.sql);
    assert!(
        c.sql
            .contains("FROM nf CROSS JOIN notes n ON n.id = nf.note_id")
            && c.sql.contains("CROSS JOIN tasks k ON k.note_id = n.id"),
        "{}",
        c.sql
    );
    // Without `not done` the done tasks' notes are needed too.
    let all = compiled("from tasks sort note.status");
    assert!(all.sql.contains("FROM tasks k) AS t0"), "{}", all.sql);
    // `nf` asks what reads the task alone (task #338): not a condition on the note,
    // nor an `or` across the two.
    let inner = |q: &str| {
        let sql = compiled(q).sql;
        let from = sql.find("FROM tasks k").expect("tasks");
        let to = sql.find(") AS t0").expect("t0");
        sql[from..to].to_owned()
    };
    let mixed = inner(
        "from tasks where not done and note.status = \"a\" and text = \"b\" \
         sort note.status",
    );
    assert!(
        mixed.contains("k.done = 0") && mixed.contains("k.text"),
        "{mixed}"
    );
    assert!(!mixed.contains("nf.") && !mixed.contains("f1."), "{mixed}");
    for q in [
        "from tasks where text = \"b\" or note.status = \"a\" sort note.status",
        "from tasks where note.status = \"a\" sort note.status",
    ] {
        assert_eq!(inner(q), "FROM tasks k", "{q}");
    }
    // Nothing decides by a field, or the query is folded: no CTE.
    for q in [
        "from tasks where not done select text, note.status sort due",
        "from tasks group by note.status select note.status, count()",
    ] {
        assert!(!compiled(q).plan.per_note, "{q}");
    }
}

#[test]
fn an_unfiltered_link_count_reads_links_alone() {
    let schema = registry();
    let compiled = |q: &str| run(&schema, &[], q).expect(q);
    let c = compiled("from notes let n = rollup(out, count) select title, n sort n");
    assert!(c.plan.rollups[0].links_only);
    assert!(c.sql.starts_with("WITH sd AS MATERIALIZED"), "{}", c.sql);
    assert!(!c.sql.contains("FROM notes t "), "{}", c.sql);
    let both =
        compiled("from notes let a = rollup(out, count) let b = rollup(out, count) select a, b");
    assert_eq!(
        both.sql.matches("sd AS MATERIALIZED").count(),
        1,
        "{}",
        both.sql
    );
    // `in` needs no sidecar list, nor does a count no clause reads.
    for q in [
        "from notes let n = rollup(in, count) select title, n sort n",
        "from notes let n = rollup(out, count) select title",
    ] {
        assert!(!compiled(q).sql.contains("sd AS"), "{q}");
    }
    for q in [
        "from notes let n = rollup(out.status, count) select n",
        "from notes let n = rollup(out[status = \"x\"], count) select n",
        "from notes let n = rollup(out.tasks, count) select n",
        "from notes let n = rollup(in.est, sum) select n",
    ] {
        let c = compiled(q);
        assert!(!c.plan.rollups[0].links_only, "{q}");
        assert!(c.sql.contains("FROM notes t "), "{q}");
    }
}

#[test]
fn a_let_no_clause_reads_is_not_computed() {
    let schema = registry();
    let compiled = |q: &str| run(&schema, &[], q).expect(q);
    let without = compiled("from notes group by status select status, count()");
    for q in [
        "from notes let n = rollup(out, count) group by status select status, count()",
        "from notes let n = rollup(out.tasks, count) let m = n + 1 \
         group by status select status, count()",
    ] {
        let c = compiled(q);
        assert_eq!(c.plan, without.plan, "{q}");
        // The aliases are numbered differently; the links are not read.
        assert!(!c.sql.contains("links"), "{q}: {}", c.sql);
    }
    let unshown =
        compiled("from notes let e = exists(owner) let n = rollup(in, count) select title");
    assert_eq!(unshown.plan, compiled("from notes select title").plan);
    // Read in `where`, directly or through another let, it is computed.
    for q in [
        "from notes let n = rollup(out, count) where n >= 0 select title, status, due, owner",
        "from notes let n = rollup(out, count) let m = n + 1 group by m select m, count()",
    ] {
        assert_eq!(compiled(q).plan.rollups.len(), 1, "{q}");
    }
}

fn repeat(n: usize, part: &str, separator: &str) -> String {
    vec![part; n].join(separator)
}

/// A limit's name, a query of a given size, and the largest size accepted.
type Limit = (&'static str, Box<dyn Fn(usize) -> String>, usize);

/// Each limit of lowering.md §8, just inside and just outside.
#[test]
fn the_limits_are_where_the_document_puts_them() {
    let schema = registry();
    let nested = |n: usize, open: &str, close: &str| {
        format!(
            "from type:project select {}budget{}",
            open.repeat(n),
            close.repeat(n)
        )
    };
    let keys = |n: usize| {
        let all: Vec<String> = (0..n).map(|i| format!("k{i} = 1")).collect();
        format!("from notes where {}", all.join(" or "))
    };
    let lets = |n: usize| {
        let all: Vec<String> = (0..n).map(|i| format!("let l{i} = {i}")).collect();
        format!("from notes {}", all.join(" "))
    };
    let rollups = |n: usize| {
        let all: Vec<String> = (0..n)
            .map(|i| format!("let r{i} = rollup(out, count)"))
            .collect();
        format!("from notes {}", all.join(" "))
    };
    let cases: Vec<Limit> = vec![
        (
            "and",
            Box::new(|n| {
                format!(
                    "from notes where {}",
                    repeat(n - 1, "title = \"a\"", " and ")
                )
            }),
            200,
        ),
        (
            "sum",
            Box::new(|n| format!("from type:project select {}", repeat(n, "budget", " + "))),
            200,
        ),
        (
            "product",
            Box::new(|n| format!("from type:project select {}", repeat(n, "budget", " * "))),
            200,
        ),
        (
            "concat",
            Box::new(|n| format!("from notes select concat({})", repeat(n, "title", ", "))),
            200,
        ),
        (
            "not",
            Box::new(|n| format!("from notes where {}true", "not ".repeat(n))),
            64,
        ),
        (
            "source not",
            Box::new(|n| format!("from {}notes", "not ".repeat(n))),
            64,
        ),
        ("parentheses", Box::new(move |n| nested(n, "(", ")")), 64),
        ("negation", Box::new(move |n| nested(n, "-", "")), 64),
        ("calls", Box::new(move |n| nested(n, "abs(", ")")), 64),
        ("keys", Box::new(keys), 40),
        (
            "columns",
            Box::new(|n| format!("from notes select {}", repeat(n, "title", ", "))),
            100,
        ),
        (
            "sort",
            Box::new(|n| format!("from notes sort {}", repeat(n, "title", ", "))),
            16,
        ),
        ("lets", Box::new(lets), 32),
        ("rollups", Box::new(rollups), 8),
    ];
    for (name, query, limit) in cases {
        assert_eq!(code_of(&schema, &[], &query(limit)), None, "{name} inside");
        assert_eq!(
            code_of(&schema, &[], &query(limit + 1)),
            Some(Code::TooLarge),
            "{name} outside"
        );
    }
}

/// Inputs that would recurse or grow without bound are refused. Test threads have
/// 2 MiB of stack, less than any thread that will run the compiler.
#[test]
fn hostile_shapes_are_refused_not_crashed_on() {
    let schema = registry();
    let too_large = Some(Code::TooLarge);
    for query in [
        format!("from notes where {}", "(".repeat(8000)),
        format!("from notes where {}true", "not ".repeat(3000)),
        format!("from {}", "(".repeat(8000)),
        format!("from notes select {}", repeat(4000, "1", "+")),
        // Within each limit, but too deep when nested into one another.
        format!(
            "from type:project select {}budget{}",
            "(".repeat(40),
            format!("{})", " + budget".repeat(30)).repeat(40)
        ),
        "x".repeat(20_000),
    ] {
        assert_eq!(code_of(&schema, &[], &query), too_large, "{:.60}", query);
    }
    // ends_with writes its first argument twice, so nesting it multiplies the SQL.
    let mut text = "owner".to_owned();
    for _ in 0..20 {
        text = format!("if(ends_with({text}, \"a\"), \"b\", \"c\")");
    }
    let query = format!("from type:project select {text}");
    assert_eq!(code_of(&schema, &[], &query), too_large);
    // The deepest tree that is accepted still compiles on this stack.
    let deep = format!(
        "from type:project select {}{}{}",
        "abs(".repeat(64),
        repeat(200, "budget", " + "),
        ")".repeat(64)
    );
    assert_eq!(code_of(&schema, &[], &deep), None);
}

#[test]
fn group_keys_and_aggregates_may_be_combined() {
    let schema = registry();
    let ok = "from type:project group by owner, status \
              select concat(owner, \"/\", status), count() + 1, sum(budget) sort count() desc";
    assert_eq!(code_of(&schema, &[], ok), None);
    for query in [
        "from type:project group by owner select concat(owner, title)",
        "from type:project group by owner select exists(due)",
        "from type:project group by owner sort due",
        "from type:project select count()",
        "from type:project group by owner select sum(count())",
    ] {
        assert_eq!(
            code_of(&schema, &[], query),
            Some(Code::NotGrouped),
            "{query}"
        );
    }
    // A refused source is one error, not one for every field after it.
    let errors = run(&schema, &[], "from type:projct where status = \"a\"").expect_err("refused");
    assert_eq!(errors.len(), 1, "{errors:?}");
    let errors = run(
        &schema,
        &[],
        "from type:project and type:task where status = \"a\"",
    )
    .expect_err("refused");
    assert_eq!(errors.len(), 1, "{errors:?}");
}

#[test]
fn the_tags_of_an_or_are_looked_for_together() {
    let schema = registry();
    let compiled = |q: &str| run(&schema, &[], q).expect(q);
    for (query, subqueries, probes) in [
        ("from #x", 1, 2),
        ("from #x or folder:\"f\"", 1, 2),
        ("from #x or #y or #z", 1, 6),
        ("from not (#x or #y)", 1, 4),
        ("from #x or folder:\"f\" or #y", 1, 4),
        ("from (#x or #y) and (#z or #w)", 2, 8),
        ("from #x and #y", 2, 4),
    ] {
        let c = compiled(query);
        for table in [
            "FROM links l",
            "FROM fields x WHERE x.note_id = n.id AND x.key = 'tags'",
        ] {
            assert_eq!(
                c.sql.matches(table).count(),
                subqueries,
                "{query}: {}",
                c.sql
            );
        }
        // The estimate still counts two for each tag.
        assert_eq!(c.plan.probes, probes, "{query}");
    }
    // One tag in an `or` stays where it stands, so its statement is unchanged.
    let one = compiled("from #x or folder:\"f\"").sql;
    assert!(one.contains("l.dst_fold = :p1 "), "{one}");
}

#[test]
fn a_tag_of_the_note_is_asked_once_of_the_note_only_beside_done() {
    let schema = registry();
    let per_note = |q: &str| run(&schema, &[], q).expect(q).plan.per_note;
    for q in [
        "from tasks where note.file.tags has #x",
        "from tasks where not done and note.file.tags has #x",
        "from tasks where done = true and not note.file.tags has #x sort due",
        "from tasks where note.file.tags has #x or note.file.tags has #y",
    ] {
        assert!(per_note(q), "{q}");
    }
    // A source no index can drive leaves the notes to drive.
    for source in [
        "notes",
        "not type:project",
        "#x",
        "#x or type:project",
        "not (folder:\"f\" and #x)",
    ] {
        let q = format!("from tasks in {source} where note.file.tags has #x");
        assert!(per_note(&q), "{q}");
    }
    // An indexed source may leave few tasks.
    for source in [
        "type:project",
        "folder:\"f\"",
        "backlinks([[f/a]])",
        "outlinks([[f/a]])",
        "#x and type:project",
        "type:project or folder:\"f\"",
    ] {
        let q = format!("from tasks in {source} where note.file.tags has #x");
        assert!(!per_note(&q), "{q}");
    }
    // Which table drives depends on `done`.
    let sql = |q: &str| run(&schema, &[], q).expect(q).sql;
    let neither = sql("from tasks where note.file.tags has #x");
    let done = sql("from tasks where done and note.file.tags has #x");
    let open = sql("from tasks in #y where not done and note.file.tags has #x select note.title");
    for q in [&neither, &done, &open] {
        assert!(q.contains("base AS NOT MATERIALIZED ("), "{q}");
    }
    for (q, list) in [
        (&neither, "SELECT DISTINCT note_id FROM tasks k)"),
        (
            &done,
            "SELECT DISTINCT +note_id AS note_id FROM tasks k WHERE k.done)",
        ),
        (
            &open,
            "SELECT note_id FROM tasks k INDEXED BY ix_tasks_open WHERE (k.done = 0) \
             GROUP BY +note_id)",
        ),
    ] {
        assert!(q.contains(list), "{q}");
    }
    assert!(
        neither.contains("CROSS JOIN tasks k ON k.note_id = n.id"),
        "{neither}"
    );
    assert!(
        done.contains("CROSS JOIN tasks k ON k.note_id = n.id"),
        "{done}"
    );
    // Under `not done` the list's notes are asked for the source and the lookups, and
    // drive: no index is named for the tasks of a note.
    let base = open.find("base AS NOT MATERIALIZED (").expect("base");
    assert!(
        open[base..]
            .contains("FROM nf CROSS JOIN tasks k ON k.note_id = nf.note_id WHERE (k.done = 0)"),
        "{open}"
    );
    assert!(!open[base..].contains("FROM links"), "{open}");
    assert!(!open[base..].contains("INDEXED BY"), "{open}");
    assert_eq!(open[..base].matches("FROM links l").count(), 2, "{open}");
    // Any other condition may leave few tasks: the statement starts with them.
    for q in [
        "from tasks where not done",
        "from tasks where note.file.tags has #x and text = \"a\"",
        "from tasks where note.file.tags has #x and due < 2026-01-01",
        "from tasks where note.file.tags has #x and note.title = \"a\"",
        "from tasks where note.file.tags has #x or done",
        "from tasks where note.title = \"a\"",
    ] {
        assert!(!per_note(q), "{q}");
    }
}

#[test]
fn a_note_field_beside_a_note_tag_keeps_the_statement_of_the_early_fields() {
    let schema = registry();
    let sql = |q: &str| run(&schema, &[], q).expect(q).sql;
    for done in ["not done and ", "done and ", ""] {
        for query in [
            format!("from tasks where {done}note.file.tags has #x sort note.status"),
            format!("from tasks where {done}note.file.tags has #x sort note.status, due"),
            format!("from tasks where {done}note.file.tags has #x and note.status = \"a\""),
        ] {
            let sql = sql(&query);
            assert!(
                sql.starts_with("WITH nf AS MATERIALIZED (SELECT t0.note_id"),
                "{query}: {sql}"
            );
            assert!(
                sql.contains("CROSS JOIN tasks k ON k.note_id = n.id"),
                "{query}: {sql}"
            );
            assert!(
                !sql.contains("+note_id") && !sql.contains("INDEXED BY"),
                "{query}: {sql}"
            );
        }
    }
    // Without one, the notes are listed from the open tasks. A field that is only shown is not read
    // before the limit.
    for query in [
        "from tasks where not done and note.file.tags has #x",
        "from tasks where not done and note.file.tags has #x select text, note.status sort due",
    ] {
        let sql = sql(query);
        assert!(sql.contains(OPEN_LIST), "{query}: {sql}");
    }
}

/// How the list of notes with an open task reads.
const OPEN_LIST: &str =
    "FROM tasks k INDEXED BY ix_tasks_open WHERE (k.done = 0) GROUP BY +note_id";

#[test]
fn a_let_keeps_the_list_of_open_tasks_unless_it_reaches_a_note_field() {
    let schema = registry();
    let sql = |q: &str| run(&schema, &[], q).expect(q).sql;
    let from = "from tasks where not done and note.file.tags has #x";
    for query in [
        format!("{from} let d = due select text sort d"),
        format!("{from} let a = due let b = a select text sort b"),
        format!("{from} let r = rollup(out, count) select text, r sort due"),
        format!("{from} let d = due where d = 2026-01-01"),
        format!("{from} let a = due let b = a where b = 2026-01-01"),
        format!("{from} let d = due select text as board group by d"),
        format!("{from} let d = due select text as calendar on d"),
        // Only shown, so computed for the page: the field is not an early one.
        format!("{from} let s = note.status select text, s sort due"),
    ] {
        let sql = sql(&query);
        assert!(sql.contains(OPEN_LIST), "{query}: {sql}");
        assert!(
            sql.contains("FROM nf CROSS JOIN tasks k ON k.note_id = nf.note_id"),
            "{query}: {sql}"
        );
    }
    for query in [
        format!("{from} let s = note.status select text sort s"),
        format!("{from} let s = note.status let t = s select text sort t"),
        format!("{from} let s = note.status where s = \"a\""),
        format!("{from} let s = note.status let t = s where t = \"a\""),
    ] {
        let sql = sql(&query);
        assert!(
            sql.starts_with("WITH nf AS MATERIALIZED (SELECT t0.note_id"),
            "{query}: {sql}"
        );
        assert!(!sql.contains("INDEXED BY"), "{query}: {sql}");
    }
}

#[test]
fn a_rollup_that_decides_the_rows_keeps_the_statement_that_starts_with_the_tasks() {
    let schema = registry();
    let from = "from tasks where not done and note.file.tags has #x let r = rollup(out, count)";
    let before_where = "from tasks let r = rollup(out, count) where not done and \
                        note.file.tags has #x";
    for query in [
        format!("{from} select text, r sort r desc"),
        format!("{from} let t = r select text sort t"),
        format!("{from} let t = r + 1 let u = t select text sort u"),
        format!("{from} where r > 0"),
        format!("{from} let t = r where t > 0"),
        format!("{before_where} and r > 0"),
        format!("{from} select text as board group by r"),
    ] {
        let c = run(&schema, &[], &query).expect(&query);
        assert!(!c.plan.per_note, "{query}: {}", c.sql);
        assert!(!c.sql.contains("nf AS"), "{query}: {}", c.sql);
        assert!(!c.sql.contains("INDEXED BY"), "{query}: {}", c.sql);
    }
    // Only shown, so computed after the limit, for the page.
    let shown = format!("{from} let t = r select text, t sort due");
    let c = run(&schema, &[], &shown).expect(&shown);
    assert!(c.sql.contains(OPEN_LIST), "{}", c.sql);
}
