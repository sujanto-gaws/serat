//! SQ end to end (task #276; FR-STR-06..09): the fixture of grammar/conformance.md §2
//! written to disk, indexed by serat-vault, serat-parse and serat-index, and every
//! case of §3 and §4 run through [`QueryService`] as the application runs it.

// Test code reads its own fixtures (ADR-0018 C1).
#![allow(clippy::disallowed_methods)]

#[path = "../../serat-sq/tests/support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::Connection;
use serat_app::query::{QueryAnswer, QueryRequest, QueryService, Ran};
use serat_index::query::{QueryRow, TableSizes, Value, WARN_WORK};
use serat_index::{CommitObserver, IndexHandle, Reader, index_path, rebuild};
use serat_parse::CommonMarkParser;
use serde_json::Value as Json;

/// 2026-03-01T00:00Z (conformance.md §1).
const MTIME: u64 = 1_772_323_200;
const TODAY: &str = "2026-03-01";

struct Fixture {
    vault: tempfile::TempDir,
    index: tempfile::TempDir,
    doc: String,
    service: QueryService,
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let full = root.join(path);
    std::fs::create_dir_all(full.parent().expect("parent")).expect("dir");
    std::fs::write(&full, bytes).expect("write");
    std::fs::File::options()
        .write(true)
        .open(&full)
        .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(MTIME)))
        .expect("mtime");
}

/// §2.1's registry as type notes (ADR-0021 decision 1).
fn type_notes(doc: &str, root: &Path) {
    for spec in support::registry(doc).0.values() {
        let mut note = String::from("---\ntype: type\nfields:\n");
        for field in &spec.fields {
            let kind = format!("{:?}", field.kind).to_lowercase();
            note.push_str(&format!("  - name: {}\n", field.name));
            if field.list {
                note.push_str(&format!("    type: list\n    items: {kind}\n"));
            } else {
                note.push_str(&format!("    type: {kind}\n"));
            }
            if let Some(values) = &field.values {
                note.push_str(&format!("    values: [{}]\n", values.join(", ")));
            }
        }
        note.push_str("---\n");
        write(root, &format!("_types/{}.md", spec.name), note.as_bytes());
    }
}

/// §2.2: a backquoted path, then its Markdown or "(binary, 10 bytes)".
fn vault_files(doc: &str, root: &Path) {
    let section = doc
        .split("### 2.2 Vault")
        .nth(1)
        .and_then(|rest| rest.split("\n## 3. Cases").next())
        .expect("§2.2");
    let mut lines = section.lines();
    let mut path = None;
    let mut written = 0;
    while let Some(line) = lines.next() {
        if line == "```markdown" {
            let mut body = String::new();
            for line in lines.by_ref().take_while(|l| *l != "```") {
                body.push_str(line);
                body.push('\n');
            }
            let path: String = path.take().expect("a path above the block");
            write(root, &path, body.as_bytes());
            written += 1;
        } else if let Some((name, rest)) = line.strip_prefix('`').and_then(|l| l.split_once('`')) {
            if rest.contains("binary") {
                write(root, name, b"0123456789");
                written += 1;
            } else {
                path = Some(name.to_owned());
            }
        }
    }
    assert_eq!(written, 12, "the files of §2.2");
}

impl Fixture {
    fn new() -> Self {
        Self::with(None)
    }

    fn with(extra: Option<(&str, &str)>) -> Self {
        let doc = support::repo("grammar/conformance.md");
        let vault = tempfile::tempdir().expect("temp");
        let index = tempfile::tempdir().expect("temp");
        type_notes(&doc, vault.path());
        vault_files(&doc, vault.path());
        if let Some((path, body)) = extra {
            write(vault.path(), path, body.as_bytes());
        }
        let source = serat_vault::Vault::open(vault.path()).expect("vault");
        rebuild(&source, &CommonMarkParser, vault.path(), index.path()).expect("rebuild");
        Self {
            vault,
            index,
            doc,
            service: QueryService::default(),
        }
    }

    fn db(&self) -> PathBuf {
        index_path(self.index.path())
    }

    fn answer(&self, text: &str, this_path: Option<&str>) -> QueryAnswer {
        let reader = Reader::open(&self.db()).expect("reader");
        self.service
            .run(
                &reader,
                &QueryRequest {
                    text,
                    today: TODAY,
                    this_path,
                },
            )
            .unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn ran(&self, text: &str) -> Ran {
        match self.answer(text, None) {
            QueryAnswer::Ran(ran) => *ran,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn sql<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        Connection::open(self.db())
            .expect("open")
            .query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    }
}

fn json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Text(s) => Json::from(s.as_str()),
        Value::Num(n) => Json::from(*n),
        Value::Bool(b) => Json::from(*b),
        Value::List(items) => Json::Array(items.iter().map(json).collect()),
    }
}

/// Numbers compare as numbers: the document writes `12`, the index answers 12.0.
fn normal(value: Json) -> Json {
    match value {
        Json::Number(n) => Json::from(n.as_f64().expect("finite")),
        Json::Array(items) => Json::Array(items.into_iter().map(normal).collect()),
        other => other,
    }
}

/// A row as the expect block writes it.
fn line(row: &QueryRow) -> (String, Json) {
    let cells = Json::Array(row.cells.iter().map(|c| json(&c.value)).collect());
    let head = match (&row.group, &row.date) {
        (Some(group), _) => format!("group {}", json(group)),
        (_, Some(date)) => format!("on {}", json(date)),
        _ => "row".to_owned(),
    };
    (head, normal(cells))
}

/// What the text of a case says beyond its query and rows (conformance.md §1): an
/// extra file, run on a second index, and the task that still owes its rows.
fn notes_of<'a>(doc: &'a str, name: &str) -> (Option<(&'a str, &'a str)>, bool) {
    let case = doc
        .split("\n#### ")
        .skip(1)
        .find(|case| case.lines().next().map(str::trim) == Some(name))
        .expect("case");
    let case = case.split("\n### ").next().expect("body");
    let extra = case.split_once("Extra file: `").map(|(_, rest)| {
        let (path, rest) = rest.split_once('`').expect("path");
        let (_, body) = rest.split_once("```markdown\n").expect("block");
        (path, body.split_once("```").expect("end").0)
    });
    (extra, case.contains("**Owed:"))
}

#[test]
fn every_case_that_runs_returns_its_rows() {
    let fixture = Fixture::new();
    let cases = support::runs(&fixture.doc);
    assert_eq!(
        cases.len(),
        support::promised(&fixture.doc, "### 3.1 Queries that run")
    );
    let mut failures = Vec::new();
    for case in cases {
        let (extra, owed) = notes_of(&fixture.doc, &case.name);
        let second = extra.map(|(path, body)| Fixture::with(Some((path, body))));
        let run_on = second.as_ref().unwrap_or(&fixture);
        let ran = match run_on.answer(&case.query, case.this.as_deref()) {
            QueryAnswer::Ran(ran) => ran,
            other => {
                failures.push(format!("{}: {other:?}", case.name));
                continue;
            }
        };
        let want: Vec<(String, Json)> = case
            .expect
            .iter()
            .filter(|l| ["row: ", "group ", "on "].iter().any(|p| l.starts_with(p)))
            .map(|l| {
                let (head, row) = l.split_once(": [").expect("a row");
                let row: Json = serde_json::from_str(&format!("[{row}")).expect("JSON");
                (head.to_owned(), normal(row))
            })
            .collect();
        let got: Vec<(String, Json)> = ran.rows.rows.iter().map(line).collect();
        if (want == got) == owed {
            let owing = if owed { "owed, yet passes: " } else { "" };
            failures.push(format!("{}: {owing}want {want:?}, got {got:?}", case.name));
        }
        assert!(
            !ran.rows.truncated && ran.rows.unresolved.is_empty(),
            "{}",
            case.name
        );
        assert!(!ran.expensive, "{}", case.name);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_refused_case_is_refused_and_every_warning_case_runs() {
    let fixture = Fixture::new();
    for case in support::rows(&fixture.doc, "### 3.2", "`too-large` needs") {
        // `types-updating` needs a mark: it is the test below.
        if case.name == "types-updating" {
            continue;
        }
        match fixture.answer(&case.query, None) {
            QueryAnswer::Refused(diagnostics) => assert!(
                diagnostics.iter().any(|d| d.code.as_str() == case.code),
                "{}: {diagnostics:?}",
                case.name
            ),
            other => panic!("{}: {other:?}", case.name),
        }
    }
    for case in support::rows(&fixture.doc, "### 3.3", "A link target") {
        let ran = fixture.ran(&case.query);
        assert!(
            ran.warnings.iter().any(|d| d.code.as_str() == case.code),
            "{}: {:?}",
            case.name,
            ran.warnings
        );
    }
}

#[test]
fn a_link_that_names_no_note_returns_no_rows_and_is_reported() {
    let fixture = Fixture::new();
    let query = "from backlinks([[nowhere]])";
    let ran = fixture.ran(query);
    assert!(ran.rows.rows.is_empty());
    let [link] = ran.rows.unresolved.as_slice() else {
        panic!("{:?}", ran.rows.unresolved);
    };
    assert_eq!(link.target, "nowhere");
    assert_eq!(&query[link.span.start..link.span.end], "[[nowhere]]");
    // Bound by the backlinks resolver: folded, and by path as well as by name.
    for query in [
        "from backlinks([[APOLLO]])",
        "from backlinks([[projects/apollo.md]])",
    ] {
        let ran = fixture.ran(query);
        assert_eq!(ran.rows.rows.len(), 2, "{query}");
        assert!(ran.rows.unresolved.is_empty(), "{query}");
    }
}

#[test]
fn a_marked_type_refuses_until_the_writer_has_finished_it() {
    let fixture = Fixture::new();
    Connection::open(fixture.db())
        .expect("open")
        .execute("INSERT INTO types_stale (name) VALUES ('project')", [])
        .expect("mark");
    assert_eq!(
        Reader::open(&fixture.db())
            .expect("reader")
            .stale_types()
            .expect("stale"),
        ["project"]
    );
    let consulting = ["from type:project", "from folder:\"journal\" select rating"];
    for query in consulting {
        match fixture.answer(query, None) {
            QueryAnswer::Refused(diagnostics) => {
                assert_eq!(diagnostics[0].code.as_str(), "types-updating", "{query}");
            }
            other => panic!("{query}: {other:?}"),
        }
    }
    // A type that is not marked is not held back.
    assert_eq!(fixture.ran("from type:contract").rows.rows.len(), 1);

    // A writer finishes what it finds and announces it: the `index.changed` a view
    // waits for.
    let (tx, rx) = channel();
    let tx = std::sync::Mutex::new(tx);
    let observer = CommitObserver::new(move |_| {
        let _ = tx.lock().expect("lock").send(());
    });
    let handle = IndexHandle::open_observed(fixture.index.path(), Some(observer)).expect("writer");
    rx.recv_timeout(Duration::from_secs(10)).expect("Finished");
    for query in consulting {
        assert!(!fixture.ran(query).rows.rows.is_empty(), "{query}");
    }
    handle.close().expect("close");
}

#[test]
fn rows_carry_the_provenance_a_write_needs() {
    let fixture = Fixture::new();
    let only = |query: &str| {
        let ran = fixture.ran(query);
        let [row] = ran.rows.rows.as_slice() else {
            panic!("{query}: {:?}", ran.rows.rows);
        };
        (row.clone(), ran.columns)
    };
    let hash = |path: &str| -> String {
        fixture.sql(&format!("SELECT hash FROM notes WHERE path = '{path}'"))
    };

    // anchor-present: the field row's bytes hold the value.
    let (row, _) = only("from type:project where owner = \"Ben\" select status");
    let source = row.source.expect("source");
    assert!(source.patchable);
    assert_eq!(source.path, "projects/borealis.md");
    assert_eq!(source.base_hash, hash("projects/borealis.md"));
    let anchor = row.cells[0].anchor.clone().expect("anchor");
    assert_eq!(anchor.count, 1);
    let field = anchor.field_id.expect("field");
    let start: usize = fixture.sql::<i64>(&format!(
        "SELECT byte_start FROM fields WHERE id = {field} AND note_id = {}",
        source.note_id
    )) as usize;
    let end: usize =
        fixture.sql::<i64>(&format!("SELECT byte_end FROM fields WHERE id = {field}")) as usize;
    let bytes = std::fs::read(fixture.vault.path().join(&source.path)).expect("read");
    assert_eq!(&bytes[start..end], b"doing");

    // anchor-absent, anchor-repeated, anchor-uncoerced.
    let (row, _) = only("from type:project where not exists(status) select status");
    let anchor = row.cells[0].anchor.clone().expect("anchor");
    assert_eq!((anchor.field_id, anchor.count), (None, 0));
    let (row, _) = only("from type:project where owner = \"Cy\" select status");
    assert_eq!(row.cells[0].value, Value::Text("active".into()));
    assert_eq!(row.cells[0].anchor.as_ref().map(|a| a.count), Some(2));
    let (row, _) = only("from type:project where owner = \"Cy\" select due");
    let anchor = row.cells[0].anchor.clone().expect("anchor");
    assert_eq!(row.cells[0].value, Value::Null);
    assert_eq!(anchor.raw.as_deref(), Some("soon"));
    assert!(anchor.field_id.is_some());
    // anchor-task-rows: the fields on task lines are not counted.
    let (row, _) = only("from type:task where title = \"Report\" select est");
    assert_eq!(row.cells[0].value, Value::Num(5.0));
    assert_eq!(row.cells[0].anchor.as_ref().map(|a| a.count), Some(1));

    // anchor-sidecar: the asset's path, the sidecar's bytes.
    let (row, _) = only("from type:contract select party");
    let source = row.source.expect("source");
    assert_eq!(source.path, "files/lease.pdf");
    assert_eq!(source.base_hash, hash("files/lease.pdf.md"));
    assert_eq!(
        source.note_id,
        fixture.sql::<i64>("SELECT id FROM notes WHERE path = 'files/lease.pdf.md'")
    );
    // anchor-bare-asset.
    let (row, _) = only("from assets where title != \"Lease\" select party");
    assert!(!row.source.expect("source").patchable);

    // anchor-none, anchor-task, and a fold has no source.
    let ran = fixture.ran("from type:project let n = rollup(out, count) select title, lens, n");
    assert!(
        ran.rows
            .rows
            .iter()
            .all(|r| r.cells.iter().all(|c| c.anchor.is_none()))
    );
    let ran = fixture.ran("from tasks select text");
    assert!(ran.rows.rows.iter().all(|r| r.task_id.is_some()));
    let ran = fixture.ran("from type:project group by owner select owner");
    assert!(ran.rows.rows.iter().all(|r| r.source.is_none()));
}

#[test]
fn the_row_cap_cuts_and_says_so() {
    let fixture = Fixture::new();
    for n in 0..510 {
        write(fixture.vault.path(), &format!("many/{n}.md"), b"x\n");
    }
    let source = serat_vault::Vault::open(fixture.vault.path()).expect("vault");
    rebuild(
        &source,
        &CommonMarkParser,
        fixture.vault.path(),
        fixture.index.path(),
    )
    .expect("rebuild");
    fixture.service.index_changed();
    let ran = fixture.ran("from folder:\"many\"");
    assert_eq!(ran.rows.rows.len(), 500);
    assert!(ran.rows.truncated);
    assert!(!fixture.ran("from folder:\"many\" limit 500").rows.truncated);
}

#[test]
fn a_views_group_key_is_of_its_kind() {
    let fixture = Fixture::new();
    let ran = fixture.ran("from tasks select text, done as table group by done");
    assert!(!ran.rows.rows.is_empty());
    for row in &ran.rows.rows {
        assert!(matches!(row.group, Some(Value::Bool(_))), "{row:?}");
        assert_eq!(row.group.as_ref(), Some(&row.cells[1].value));
    }
}

#[test]
fn a_query_over_the_warning_estimate_runs_and_says_so() {
    let fixture = Fixture::new();
    // No joins and no probes: the estimate is the number of notes.
    for (notes, expensive) in [(WARN_WORK, false), (WARN_WORK + 1, true)] {
        fixture.service.seed_sizes(TableSizes {
            notes,
            ..TableSizes::default()
        });
        let ran = fixture.ran("from notes");
        assert_eq!((ran.work, ran.expensive), (notes, expensive));
        assert!(!ran.rows.rows.is_empty());
    }
    // The next `index.changed` counts again.
    fixture.service.index_changed();
    assert!(!fixture.ran("from notes").expensive);
}
