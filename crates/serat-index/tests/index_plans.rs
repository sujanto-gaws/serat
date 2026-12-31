//! The indexes of `user_version` 18 (ADR-0022 Amendment 2, task #297) and 19 (Amendment 4,
//! task #343): their columns, and the plans that depend on them. The plans of the pivot's
//! `ix_fields_note_key` and of a tag's `ix_links_tag` (Amendment 5) are pinned on compiled
//! queries in `bench/budget/tests/pivot_plan.rs` and `tag_index.rs`.
//!
//! Serves **NFR-PRF-05**, **FR-STR-06** (link rollups) and **FR-VLT-12** (the online-only
//! list). Each plan is checked before and after `ANALYZE`, because a new index has no
//! statistics until the first one runs.

use rusqlite::Connection;
use serat_index::schema;

/// 300 local notes and 30 online-only ones; every local note links to eleven others.
fn fixture() -> Connection {
    let conn = schema::open_in_memory().expect("open");
    schema::bootstrap(&conn).expect("bootstrap");
    conn.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 330)
         INSERT INTO notes(id, path, kind, mtime, size, hash, local)
           SELECT i, 'n' || i || '.md', 'note', 0, 0,
                  iif(i > 300, '', 'h'), iif(i > 300, 0, 1) FROM n;
         WITH RECURSIVE r(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM r WHERE i < 3299)
         INSERT INTO links(src_note, dst_note, dst_path, dst_fold, kind)
           SELECT i % 300 + 1, (i * 7) % 300 + 1, 'x', 'x', 'wiki' FROM r;",
    )
    .expect("rows");
    conn
}

fn plan(conn: &Connection, sql: &str) -> String {
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect(sql);
    let parameters = vec![1i64; stmt.parameter_count()];
    let rows: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(parameters), |r| {
            r.get::<_, String>(3)
        })
        .expect("plan")
        .map(|r| r.expect("row"))
        .collect();
    rows.join("\n")
}

fn before_and_after_analyze(check: impl Fn(&Connection)) {
    let conn = fixture();
    check(&conn);
    conn.execute_batch("ANALYZE").expect("analyze");
    check(&conn);
}

#[test]
fn the_link_fields_and_not_local_indexes_hold_these_columns() {
    let conn = fixture();
    let columns = |index: &str| -> Vec<String> {
        conn.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno")
            .expect("prepare")
            .query_map([index], |r| r.get(0))
            .expect("query")
            .map(|r| r.expect("row"))
            .collect()
    };
    assert_eq!(
        columns("ix_fields_note_key"),
        ["note_id", "key", "on_task", "val_text"]
    );
    assert_eq!(columns("ix_links_src"), ["src_note"]);
    assert_eq!(columns("ix_links_tag"), ["src_note", "dst_fold"]);
    let tag: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'ix_links_tag'",
            [],
            |r| r.get(0),
        )
        .expect("sql");
    assert!(tag.ends_with("WHERE kind = 'tag'"), "{tag}");
    assert_eq!(columns("ix_links_dst"), ["dst_note", "src_note"]);
    assert_eq!(columns("ix_notes_not_local"), ["path"]);
    let not_local: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'ix_notes_not_local'",
            [],
            |r| r.get(0),
        )
        .expect("sql");
    assert!(not_local.ends_with("WHERE local = 0"), "{not_local}");
}

#[test]
fn an_inbound_count_reads_only_ix_links_dst() {
    // The neighbours of `rollup(in, ...)` as serat-sq lowers them today, inside its
    // count, and the count over `links` alone of ADR-0022 Amendment 2 decision 2.
    let statements = [
        "SELECT (SELECT count(*) FROM notes t
                   LEFT JOIN notes ta ON ta.sidecar_path = t.path
                  WHERE t.id IN (SELECT l.src_note FROM links l WHERE l.dst_note IN (s.id, ?1))
                    AND t.id <> s.id)
           FROM notes s",
        "SELECT (SELECT count(DISTINCT l.src_note) FROM links l
                  WHERE l.dst_note IN (s.id, ?1) AND l.src_note <> s.id)
           FROM notes s",
    ];
    before_and_after_analyze(|conn| {
        for sql in statements {
            let plan = plan(conn, sql);
            assert!(
                plan.contains("SEARCH l USING COVERING INDEX ix_links_dst (dst_note=?"),
                "{plan}"
            );
        }
    });
}

#[test]
fn the_unread_note_reads_use_the_partial_index() {
    // The count, the switcher's paths and a page of the list (#402).
    let statements = [
        "SELECT count(*) FROM notes WHERE unread_reason IS NOT NULL",
        serat_index::switcher::SQL_UNREAD,
        "SELECT path, unread_reason FROM notes WHERE unread_reason IS NOT NULL \
         ORDER BY path LIMIT ?1 OFFSET ?2",
    ];
    before_and_after_analyze(|conn| {
        for sql in statements {
            let plan = plan(conn, sql);
            assert!(plan.contains("INDEX ix_notes_unread"), "{sql}\n{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{sql}\n{plan}");
        }
    });
}

#[test]
fn the_online_only_reads_use_the_partial_index() {
    // The count, the switcher's paths and a page of the online-only list (task #275).
    let statements = [
        "SELECT count(*) FROM notes WHERE local = 0",
        serat_index::switcher::SQL_NOT_LOCAL,
        "SELECT path, size, kind FROM notes WHERE local = 0 ORDER BY path LIMIT ?1 OFFSET ?2",
    ];
    before_and_after_analyze(|conn| {
        for sql in statements {
            let plan = plan(conn, sql);
            assert!(plan.contains("INDEX ix_notes_not_local"), "{sql}\n{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{sql}\n{plan}");
        }
    });
}
