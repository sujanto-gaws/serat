//! A change to what is derived from unchanged bytes, or to the index's definitions,
//! raises `INDEX_VERSION` (ADR-0002, C-02; architecture §3.1.2, ruling for task #402):
//! the hash gate never reads an unchanged file again, so an old index would keep the old
//! rows. Here because the real parser and the index meet here.
//!
//! **Each later parser fix adds the note that showed the fault to [`NOTES`].**

use std::fs;

use rusqlite::Connection;
use serat_index::schema::{DERIVED_HASHES, INDEX_VERSION};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// The fixed set. Written by this test, byte for byte: git would turn CRLF into LF.
const NOTES: &[(&str, &[u8])] = &[
    // A link across a blank line, CRLF (#397) and LF.
    ("crlf-link.md", b"a [[one\r\n\r\ntwo]] b [[three]]\r\n"),
    ("lf-link.md", b"a [[one\n\ntwo]] b\n"),
    // A table under a lazy header, and lone CRs (#400).
    ("lazy-table.md", b"> a|b\n> -|-\n>    [l](u)|>\xc3\xa9\n"),
    (
        "lazy-list.md",
        b"- item\na|[l](u)\n  -|-\n  b|[l](u)|`#c` #d\n",
    ),
    (
        "lone-cr.md",
        b"a\r\r[l](u) #t\r[k:: v]\rafter\r- [ ] do due:: 2026-01-02\r",
    ),
    // The pipe of a link in a table (#408).
    (
        "table-link.md",
        b"| h |\n|---|\n| [[Note\\|name]] ![[x.png\\|100]] |\n",
    ),
    // Code in a footnote (#409).
    (
        "footnote-code.md",
        b"a[^1]\n\n[^1]: see `#in` `[[in]]` #out\n\n    ```\n    #also [[also]]\n    ```\n",
    ),
    // Positions after an escaped pipe in a table cell (#413).
    (
        "cell-positions.md",
        b"|h|\n|-|\n| a\\|b \\| [l](u) #tag [k:: v] [[w]] |\n",
    ),
    // An escaped pipe before code and a field in one cell (#413).
    (
        "cell-code.md",
        b"|a|\n|-|\n|\\|\\|\\|\\| #r `#c` [k:: v]|\n",
    ),
    // A footnote that is referred to, with code in its definition (#409).
    ("footnote-used.md", b"a\n\n[^1]: see `#in` `[[in]]`\n"),
    // A table cell holds no task, and a task split off above a table (#401).
    (
        "task-ranges.md",
        b"- [ ] do a\\|b [l](u) due:: 2026-01-02\n  |h|\n  |-|\n  |[ ] not one [k:: v]|\n",
    ),
    // What the reader makes of escapes, block ids and inline HTML (#415).
    (
        "link-reading.md",
        include_bytes!("../../../bench/compat/corpus/links/link-reading.md"),
    ),
    // A lone CR in the frontmatter, which once gave a task another's box (#401).
    (
        "cr-frontmatter.md",
        b"---\nq: 1\rz: 1\n---\n- [ ] one\n- [ ] two\n- [ ] three\n",
    ),
    // A code span onto a tab line, and what follows it (#401).
    ("tab-span-link.md", b">>a `x\n>\ty`[l](u)[k:: v]\n"),
    (
        "tab-span-task.md",
        b"1. - [ ] a `x\n\ty` [due:: 2026-01-02](u) b\n",
    ),
    (
        "tab-span-wrapped.md",
        b">>a *`x\n>\ty`*[l](u)[k:: v]\n",
    ),
    // Where the properties end (#426).
    ("early-close.md", b"---\na: 1\n---\n\n# H\n\n[[x]]\n\n---\r\nmore\n"),
    // Each frontmatter form of #379, and the values #380 puts in search.
    (
        "frontmatter.md",
        b"---\ntype: project\ndue: soon\nwhen: 2026-03-04\nn: 3\nflag: true\n\
          aliases: [Front, Matter]\ntags:\n  - alpha\n  - beta\nnested:\n  inner: 1\n\
          unquoted:\n  - [[Link]]\nmaps:\n  - k: v\nblock: |\n  type: other\n  text\n\
          folded: >\n  more\n  text\ncontinued: one\n  two\nquote: \"open\nbad line\n\
          quoted: \"[[Quoted]]\"\n---\n# Body\n",
    ),
    // What of a frontmatter goes into search (#380): no key and no comment, a `#` kept
    // in a block text and in quotes, a refused key's line whole.
    (
        "properties.md",
        b"---\n# gone\nkept: one # gone\nb: |\n  # budget\n  two\nq: \"three\n  # four\" # gone\n\
          due date: five\nl:\n- six # gone\nf: [a,\n  'x # y'] # gone\nn: > 50\n---\n",
    ),
    // A `#` line in a block text is in search (#380): after an indent digit, and in an
    // item without a key.
    (
        "block-comments.md",
        b"---\nk: >2\n  # budget\nl:\n- |\n  # forecast\n  two\n---\n",
    ),
    // Refused forms (#379): each gives no property and its key no field.
    (
        "refused.md",
        b"---\ndue:2026-01-01\np:\n- [[A]]\nc: a\n  b\nat: @x\nq: [\"a\" b, [T](u)]\nw: a\n- b\n\
          just text\n  type: nope\nm: {a\n---\n",
    ),
    // Structure: headings, block refs, tasks, embeds, markdown links.
    (
        "body.md",
        b"# A\n## B\ntext ^ref\n\n![[doc.pdf]] [m](lf-link.md) [[frontmatter#Body]] [[body#^ref]]\n\n\
          - [x] done owner:: me est:: 2\n- [ ] open [[missing]]\n\n```\n#no\n```\n",
    ),
    // When a `#` opens a tag, and the space before a link's `#` (#402).
    (
        "tags.md",
        b"[[a #H]] foo#bar [t](b.md#sec) https://x/y#sec (#tag)\n",
    ),
    ("latin1.md", b"# caf\xe9\n"),
    ("empty.md", b""),
    (
        "types/project.md",
        b"---\ntype: type\nname: project\nfields:\n  due: date\n  status: [open, done]\n---\n",
    ),
    ("doc.pdf", b"%PDF-1.7\n"),
    ("doc.pdf.md", b"---\nstatus: open\n---\nAbout the file.\n"),
];

#[test]
fn what_is_derived_matches_the_index_version() {
    let listed = DERIVED_HASHES
        .iter()
        .find(|(version, _)| *version == INDEX_VERSION)
        .map(|(_, hash)| *hash);
    let found = derived_hash();
    assert_eq!(found, derived_hash(), "two builds of one vault differ");
    assert_eq!(
        listed,
        Some(found.as_str()),
        "What an index holds for unchanged files, or its definitions, is not what \
         INDEX_VERSION {INDEX_VERSION} stands for. Raise INDEX_VERSION and the schema's \
         user_version, and add a pair for the new version, with the hash {found}, to \
         DERIVED_HASHES (serat-index/src/schema.rs). Only a pair that is not yet on main \
         may be edited instead."
    );
}

/// Build an index of [`NOTES`] and hash its definitions and what it derived.
fn derived_hash() -> String {
    let vault = tempfile::tempdir().expect("vault");
    for (path, bytes) in NOTES {
        let file = vault.path().join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        fs::write(file, bytes).expect("write");
    }
    let dir = tempfile::tempdir().expect("index");
    let source = Vault::open(vault.path()).expect("open");
    let report = serat_index::rebuild(&source, &CommonMarkParser, vault.path(), dir.path())
        .expect("rebuild");
    assert_eq!(report.notes, NOTES.len(), "every file of the set has a row");
    let conn = Connection::open(serat_index::index_path(dir.path())).expect("open");

    let mut text = String::new();
    for line in definitions(&conn).into_iter().chain(derived(&conn)) {
        text.push_str(&line);
        text.push('\n');
    }
    serat_vault::hash_bytes(text.as_bytes()).to_hex()
}

fn strings(conn: &Connection, sql: &str) -> Vec<String> {
    let mut statement = conn.prepare(sql).expect("prepare");
    statement
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

/// Tables, indexes and triggers, without comments and extra white space, and without
/// the tables SQLite and FTS5 make for themselves.
fn definitions(conn: &Connection) -> Vec<String> {
    strings(
        conn,
        "SELECT sql FROM sqlite_master
          WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite~_%' ESCAPE '~'
            AND NOT (type = 'table' AND name LIKE 'blocks~_fts~_%' ESCAPE '~')
          ORDER BY type, name",
    )
    .iter()
    .map(|sql| {
        sql.lines()
            .map(|line| line.split("--").next().unwrap_or_default())
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
    })
    .collect()
}

/// Every row of every table but `index_meta`, and every term of the full-text index:
/// paths in place of row ids, no times of the file or of the run, in a fixed order.
fn derived(conn: &Connection) -> Vec<String> {
    let note = |column: &str| format!("(SELECT path FROM notes WHERE id = t.{column})");
    let block = |column: &str| {
        format!(
            "(SELECT n.path || '#' || b.ord FROM blocks b JOIN notes n ON n.id = b.note_id
               WHERE b.id = t.{column})"
        )
    };
    let tables = strings(
        conn,
        "SELECT name FROM sqlite_master
          WHERE type = 'table' AND name <> 'index_meta'
            AND name NOT LIKE 'sqlite~_%' ESCAPE '~' AND name NOT LIKE 'blocks~_fts%' ESCAPE '~'
          ORDER BY name",
    );
    let mut out = Vec::new();
    for table in tables {
        let columns: Vec<String> = strings(
            conn,
            &format!("SELECT name FROM pragma_table_info('{table}') ORDER BY cid"),
        )
        .iter()
        .filter_map(|column| match column.as_str() {
            "id" | "mtime" | "extracted_at" => None,
            "note_id" | "src_note" | "dst_note" | "after_note" => Some(note(column)),
            "block_id" | "src_block" => Some(block(column)),
            _ => Some(format!("t.{column}")),
        })
        .map(|value| format!("quote({value})"))
        .collect();
        let mut rows = strings(
            conn,
            &format!("SELECT {} FROM {table} t", columns.join(" || '|' || ")),
        );
        rows.sort();
        out.push(table);
        out.append(&mut rows);
    }
    conn.execute_batch(
        "CREATE VIRTUAL TABLE temp.terms USING fts5vocab(main, blocks_fts, instance)",
    )
    .expect("vocabulary");
    let mut terms = strings(
        conn,
        "SELECT quote(v.term) || '|' || quote(n.path) || '|' || b.ord || '|' || v.\"offset\"
           FROM temp.terms v JOIN blocks b ON b.id = v.doc JOIN notes n ON n.id = b.note_id",
    );
    assert!(!terms.is_empty(), "the full-text index has terms");
    terms.sort();
    out.append(&mut terms);
    out
}
