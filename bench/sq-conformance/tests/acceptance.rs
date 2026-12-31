//! Acceptance criteria that entered P2 with PRD v1.23, and the typed-PDF query of
//! FR-BIN-04 (task #368; FR-STR-12, US-15, FR-LNS-05, FR-LNS-06, US-28, FR-BIN-04;
//! ADR-0010, ADR-0022; TC-194..TC-196).
//!
//! Each test builds its own vault, too large or too particular for the shared
//! fixture of `grammar/conformance.md`, indexes it with serat-index and runs the
//! statement through the product's executor. Every expected value is worked out by
//! hand from the criterion and the files written here.

use std::collections::BTreeSet;
use std::path::Path;

use serat_index::query::{QueryOutcome, QueryRow, ROW_CAP, Value};
use serat_index::read::Reader;
use serat_index::{index_path, rebuild};
use serat_parse::CommonMarkParser;
use serat_sq::{Context, compile};
use serat_vault::Vault;

const TODAY: &str = "2026-03-01";

fn put(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    std::fs::create_dir_all(full.parent().expect("parent")).expect("dir");
    std::fs::write(full, content).expect("write");
}

/// Indexes `files` and runs `query` on the result.
fn answer(files: &[(String, String)], query: &str) -> Vec<QueryRow> {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    for (path, content) in files {
        put(vault.path(), path, content);
    }
    let source = Vault::open(vault.path()).expect("open vault");
    let report = rebuild(&source, &CommonMarkParser, vault.path(), index.path()).expect("rebuild");
    assert_eq!(report.skipped, 0);
    let reader = Reader::open(&index_path(index.path())).expect("reader");
    let unread = reader.unread_notes_page(0, 1).expect("unread");
    assert_eq!(unread.total, 0, "{:?}", unread.notes);
    let outcome = reader
        .snapshot(|snapshot| {
            let types = snapshot.types()?;
            let stale = snapshot.stale_types()?;
            let compiled = compile(
                query,
                &Context {
                    schema: &types,
                    stale: &stale,
                    today: TODAY,
                    this_note: None,
                    row_cap: ROW_CAP,
                },
            )
            .unwrap_or_else(|e| panic!("{query}: {e:?}"));
            assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
            snapshot.run(&compiled.statement(), &snapshot.table_sizes()?)
        })
        .expect("run");
    match outcome {
        QueryOutcome::Rows { rows, .. } => {
            assert!(!rows.truncated && rows.unresolved.is_empty());
            rows.rows
        }
        other => panic!("{query}: {other:?}"),
    }
}

fn file(path: impl Into<String>, content: impl Into<String>) -> (String, String) {
    (path.into(), content.into())
}

fn text(s: &str) -> Value {
    Value::Text(s.to_owned())
}

fn values(row: &QueryRow) -> Vec<Value> {
    row.cells.iter().map(|c| c.value.clone()).collect()
}

fn path(row: &QueryRow) -> &str {
    &row.source.as_ref().expect("a source note").path
}

fn type_note(name: &str, fields: &str) -> (String, String) {
    file(
        format!("_types/{name}.md"),
        format!("---\ntype: type\nname: {name}\nfields:\n{fields}---\n"),
    )
}

/// TC-194: FR-STR-12, US-15. "Given a project linking five task notes with
/// estimates, when a sum rollup is queried, then the returned value equals the sum
/// of those five."
#[test]
fn tc_194_a_sum_rollup_over_five_linked_task_notes() {
    let mut files = vec![
        type_note("task", "  - name: est\n    type: number\n"),
        type_note("project", "  - name: owner\n    type: text\n"),
        // One link is written twice: that note still counts once.
        file(
            "Atlas.md",
            "---\ntype: project\ntitle: Atlas\n---\n[[t1]] [[t2]] [[t3]] [[t4]] [[t5]] [[t1]] [[memo]]\n",
        ),
        // Not a task, though it has an estimate.
        file("memo.md", "---\nest: 1000\n---\n"),
        // A task nobody links.
        file("t6.md", "---\ntype: task\nest: 100\n---\n"),
    ];
    for (name, est) in [("t1", 2), ("t2", 3), ("t3", 5), ("t4", 7), ("t5", 11)] {
        files.push(file(
            format!("{name}.md"),
            format!("---\ntype: task\nest: {est}\n---\n"),
        ));
    }
    let rows = answer(
        &files,
        "from type:project let total = rollup(out[type = \"task\"].est, sum) \
         let n = rollup(out[type = \"task\"], count) select title, total, n",
    );
    // 2 + 3 + 5 + 7 + 11 = 28.
    assert_eq!(rows.len(), 1);
    assert_eq!(
        values(&rows[0]),
        [text("Atlas"), Value::Num(28.0), Value::Num(5.0)]
    );
}

/// TC-195: FR-LNS-06, US-28, and the task row of FR-LNS-05. "Given tasks in 30
/// notes, when an overdue query runs, then all matching tasks are returned with
/// their source note." Overdue is open and due before today.
#[test]
fn tc_195_overdue_tasks_from_thirty_notes() {
    let mut files = Vec::new();
    let mut expected = BTreeSet::new();
    for n in 1..=30_u32 {
        let note = format!("notes/n{n:02}.md");
        // Due between 2026-02-01 and 2026-02-28, the last of which is yesterday.
        let due = format!("2026-02-{:02}", (n - 1) % 28 + 1);
        let mut body = format!(
            "---\ntitle: Note {n:02}\n---\n- [ ] late {n:02} [due:: {due}] [owner:: Ben] [est:: {n}]\n"
        );
        expected.insert((note.clone(), format!("late {n:02}"), due, n.to_string()));
        // Four kinds of task that are not overdue.
        body.push_str(&match n % 4 {
            0 => format!("- [x] done {n:02} [due:: 2026-02-01]\n"),
            1 => format!("- [ ] today {n:02} [due:: {TODAY}]\n"),
            2 => format!("- [ ] later {n:02} [due:: 2026-03-02]\n"),
            _ => format!("- [ ] undated {n:02}\n"),
        });
        // One note holds two overdue tasks.
        if n == 7 {
            body.push_str("- [ ] second [due:: 2025-12-31] [owner:: Ben] [est:: 40]\n");
            expected.insert((
                note.clone(),
                "second".into(),
                "2025-12-31".into(),
                "40".into(),
            ));
        }
        files.push(file(note, body));
    }
    let rows = answer(
        &files,
        "from tasks where not done and due < today() \
         select text, due, est, owner, status, note.title",
    );
    assert_eq!(rows.len(), 31);
    let mut got = BTreeSet::new();
    for row in &rows {
        assert!(row.task_id.is_some());
        let cells = values(row);
        let (Value::Text(task), Value::Text(due), Value::Num(est)) =
            (&cells[0], &cells[1], &cells[2])
        else {
            panic!("{cells:?}");
        };
        let number = &path(row)["notes/n".len()..path(row).len() - ".md".len()];
        assert_eq!(
            cells[3..],
            [text("Ben"), text("open"), text(&format!("Note {number}"))]
        );
        got.insert((
            path(row).to_owned(),
            task.clone(),
            due.clone(),
            est.to_string(),
        ));
    }
    assert_eq!(got, expected);
}

/// TC-196: FR-BIN-04. "Given typed PDFs with an expires field, when a date-range
/// query is run, then matching PDFs are returned." Both ends of the range are in.
#[test]
fn tc_196_a_date_range_over_typed_pdfs() {
    // Only PDFs are typed here, so this does not show that other typed files are excluded.
    let mut files = vec![type_note("contract", "  - name: expires\n    type: date\n")];
    let mut pdf = |name: &str, sidecar: Option<&str>| {
        files.push(file(format!("files/{name}.pdf"), "%PDF-1.4\n"));
        if let Some(expires) = sidecar {
            files.push(file(
                format!("files/{name}.pdf.md"),
                format!("---\ntype: contract\ntitle: {name}\n{expires}---\n"),
            ));
        }
    };
    pdf("before", Some("expires: 2026-02-28\n"));
    pdf("first", Some("expires: 2026-03-01\n"));
    pdf("middle", Some("expires: 2026-03-15\n"));
    pdf("last", Some("expires: 2026-03-31\n"));
    pdf("after", Some("expires: 2026-04-01\n"));
    pdf("open-ended", Some(""));
    pdf("untyped", None);
    // A note of the type, inside the range, is not a PDF.
    files.push(file(
        "Draft.md",
        "---\ntype: contract\ntitle: Draft\nexpires: 2026-03-15\n---\n",
    ));
    let rows = answer(
        &files,
        "from type:contract and assets where expires >= 2026-03-01 and expires <= 2026-03-31 \
         select file.path, expires sort expires",
    );
    let got: Vec<_> = rows.iter().map(|r| (path(r), values(r))).collect();
    let want = [
        ("files/first.pdf", "2026-03-01"),
        ("files/middle.pdf", "2026-03-15"),
        ("files/last.pdf", "2026-03-31"),
    ]
    .map(|(p, date)| (p, vec![text(p), text(date)]));
    assert_eq!(got, want);
}
