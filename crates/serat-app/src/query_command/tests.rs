//! The command's handler against a real vault, writer and index (task #285).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::{TimeZone, offset};
use rusqlite::Connection;
use serat_index::query::{TableSizes, WARN_WORK};

use crate::cli::Boot;
use crate::ipc::{
    IndexState, IpcError, OpenVaultArgs, QueryAnswer, QueryArgs, QueryColumnKind, QueryValue,
    QueryWarning, Span, WriteFileArgs,
};
use crate::startup::Startup;
use crate::state::AppState;

const PROJECT_TYPE: &str = "---\ntype: type\nfields:\n  - name: status\n    type: text\n  - name: rating\n    type: number\n---\n";

struct Open {
    state: Arc<AppState>,
    dir: tempfile::TempDir,
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Open {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        for (path, text) in [
            ("_types/project.md", PROJECT_TYPE),
            (
                "a.md",
                "---\ntype: project\nstatus: doing\nrating: 2\n---\n",
            ),
            ("b.md", "---\ntype: project\nstatus: done\nrating: 5\n---\n"),
        ] {
            let full = dir.path().join(path);
            std::fs::create_dir_all(full.parent().expect("parent")).expect("dir");
            std::fs::write(full, text).expect("fixture");
        }
        let state = Arc::new(
            AppState::with_settings(
                Arc::new(Startup::begin()),
                Boot::default(),
                crate::settings::Settings::default(),
            )
            .with_walk_gate(Duration::ZERO),
        );
        state
            .open_vault(OpenVaultArgs {
                root: dir.path().display().to_string(),
            })
            .expect("open");
        wait_until("Ready", || {
            matches!(state.index_status().state, IndexState::Ready { .. })
        });
        Self { state, dir }
    }

    /// Through the future the `#[tauri::command]` awaits.
    fn query(&self, text: &str) -> Result<QueryAnswer, IpcError> {
        tauri::async_runtime::block_on(self.state.query_off_thread(QueryArgs {
            text: text.to_owned(),
            this_path: None,
            today: Some("2026-03-01".to_owned()),
        }))
    }

    /// Wait until the writer has done its start-up work: it finishes whatever is marked
    /// in `types_stale` when it first gets to it, which may be after `Ready`. A flush
    /// is answered after that, so a mark made from here on stays (#431).
    fn settle_writer(&self) {
        wait_until("the writer", || self.state.flush_index_for_bench());
    }

    fn database(&self) -> std::path::PathBuf {
        self.dir.path().join(Path::new(".serat/index.db"))
    }

    fn write_note(&self, path: &str, text: &str) {
        self.state
            .write_file(WriteFileArgs {
                path: path.to_owned(),
                text: text.to_owned(),
                base_hash: None,
            })
            .expect("write");
    }

    fn seed(&self, notes: u64) {
        let (_, _, service) = self.state.query_context().expect("open");
        service.seed_sizes(TableSizes {
            notes,
            by_type: [("project".to_owned(), notes)].into(),
            ..TableSizes::default()
        });
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.state.close_vault();
    }
}

#[test]
fn a_typed_query_returns_rows_whose_cells_carry_anchors() {
    let open = Open::new();
    let answer = open
        .query("from type:project select status as \"state\", rating sort rating")
        .expect("runs");
    let columns: Vec<_> = answer
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.kind))
        .collect();
    assert_eq!(
        columns,
        [
            ("state", QueryColumnKind::Text),
            ("rating", QueryColumnKind::Num)
        ]
    );
    assert!(answer.warnings.is_empty() && !answer.truncated);
    let [first, second] = answer.rows.as_slice() else {
        panic!("{:?}", answer.rows);
    };
    assert_eq!(first.cells[0].value, QueryValue::Text("doing".into()));
    assert_eq!(second.cells[1].value, QueryValue::Num(5.0));
    let source = first.source.as_ref().expect("source");
    assert_eq!((source.path.as_str(), source.patchable), ("a.md", true));
    let anchor = first.cells[0].anchor.as_ref().expect("anchor");
    let hash: String = Connection::open(open.database())
        .expect("db")
        .query_row("SELECT hash FROM notes WHERE path = 'a.md'", [], |r| {
            r.get(0)
        })
        .expect("hash");
    assert_eq!(anchor.base_hash, hash);
    assert!(anchor.field_id.is_some());
    assert_eq!(anchor.count, 1);
}

#[test]
fn a_grouped_querys_cells_have_no_anchor_and_no_source() {
    let open = Open::new();
    let answer = open
        .query("from type:project group by status select status, count()")
        .expect("runs");
    assert_eq!(answer.rows.len(), 2);
    for row in &answer.rows {
        assert!(row.source.is_none());
        assert!(row.cells.iter().all(|c| c.anchor.is_none()));
    }
}

#[test]
fn a_link_to_no_note_is_a_warning() {
    let open = Open::new();
    let answer = open.query("from backlinks([[nowhere]])").expect("runs");
    assert!(answer.rows.is_empty());
    assert_eq!(
        answer.warnings,
        [QueryWarning::UnresolvedLink {
            targets: vec!["nowhere".to_owned()]
        }]
    );
}

#[test]
fn a_stale_type_refuses_and_runs_once_the_writer_has_finished_it() {
    let open = Open::new();
    let query = "from type:project";
    open.settle_writer();
    Connection::open(open.database())
        .expect("db")
        .execute("INSERT INTO types_stale (name) VALUES ('project')", [])
        .expect("mark");
    assert!(matches!(
        open.query(query),
        Err(IpcError::TypesUpdating { .. })
    ));
    // A type note makes the writer declare, and then finish every mark.
    open.write_note("_types/other.md", PROJECT_TYPE);
    wait_until("the writer to finish", || open.query(query).is_ok());
    assert_eq!(open.query(query).expect("runs").rows.len(), 2);
}

#[test]
fn an_expensive_query_warns_with_its_estimate_until_the_next_commit_recounts() {
    let open = Open::new();
    open.seed(WARN_WORK + 1);
    let answer = open.query("from notes").expect("runs");
    assert_eq!(
        answer.warnings,
        [QueryWarning::Expensive {
            estimate: WARN_WORK + 1
        }]
    );
    // The commit observer tells the vault's query service.
    open.write_note("c.md", "c\n");
    wait_until("a recount", || {
        open.query("from notes").expect("runs").warnings.is_empty()
    });
    let answer = open.query("from notes").expect("runs");
    assert!(
        answer
            .rows
            .iter()
            .any(|row| row.source.as_ref().is_some_and(|s| s.path == "c.md")),
        "{:?}",
        answer.rows
    );
}

#[test]
fn a_query_over_the_refusal_tier_is_not_run() {
    let open = Open::new();
    open.seed(serat_index::query::REFUSE_WORK + 1);
    assert_eq!(
        open.query("from notes"),
        Err(IpcError::Expensive {
            estimate: serat_index::query::REFUSE_WORK + 1
        })
    );
}

#[test]
fn a_compile_error_carries_its_code_and_range_in_bytes_and_utf16() {
    let open = Open::new();
    // U+1D11E is 4 bytes and 2 UTF-16 units.
    let text = "from type:project where status = \"\u{1D11E}\" and nope = 1";
    let Err(IpcError::SqCompile { diagnostics }) = open.query(text) else {
        panic!("not refused");
    };
    let found = &diagnostics[0];
    assert_eq!(found.code, "unknown-field");
    let bytes = text.find("nope").expect("nope");
    assert_eq!(found.byte_start as usize, bytes);
    assert_eq!(found.byte_end as usize, bytes + 4);
    let units = text[..bytes].encode_utf16().count() as u32;
    assert_eq!(
        found.span,
        Span {
            start: units,
            end: units + 4
        }
    );
}

#[test]
fn an_index_that_is_not_ready_and_no_vault_are_errors() {
    let open = Open::new();
    open.state.release_index();
    // Retried: on Windows a catch-up's short-lived reader may still hold the file.
    wait_until("the index removed", || {
        std::fs::remove_file(open.database()).is_ok()
    });
    assert!(matches!(
        open.query("from notes"),
        Err(IpcError::IndexUnavailable {
            state: IndexState::Unavailable { .. }
        })
    ));
    open.state.close_vault();
    assert!(matches!(
        open.query("from notes"),
        Err(IpcError::VaultNotFound { .. })
    ));
}

fn ask(open: &Open, text: &str, this_path: &str, today: &str) -> Result<QueryAnswer, IpcError> {
    open.state.query(&QueryArgs {
        text: text.to_owned(),
        this_path: Some(this_path.to_owned()),
        today: Some(today.to_owned()),
    })
}

#[test]
fn this_is_the_note_at_this_path_and_a_path_outside_the_vault_is_refused() {
    let open = Open::new();
    let query = "from type:project where status = this.status";
    let answer = ask(&open, query, "b.md", "2026-03-01").expect("runs");
    let paths: Vec<_> = answer
        .rows
        .iter()
        .map(|row| row.source.as_ref().expect("source").path.as_str())
        .collect();
    assert_eq!(paths, ["b.md"]);
    assert!(matches!(
        ask(&open, query, "../x.md", "2026-03-01"),
        Err(IpcError::PathEscapesVault { .. })
    ));
}

#[test]
fn a_today_that_is_not_a_day_is_refused() {
    let open = Open::new();
    for today in ["", "tomorrow", "2026-3-1", "2026-02-30", "2026-03-01T00:00"] {
        let Err(IpcError::SqCompile { diagnostics }) = ask(&open, "from notes", "a.md", today)
        else {
            panic!("{today:?} was accepted");
        };
        assert_eq!(diagnostics[0].code, "bad-date", "{today:?}");
    }
}

#[test]
fn today_is_the_day_in_the_users_zone_not_in_utc() {
    let day_at = |instant: &str, hours: i8| {
        let zone = TimeZone::fixed(offset(hours));
        super::day_of(
            &instant
                .parse::<Timestamp>()
                .expect("instant")
                .to_zoned(zone),
        )
    };
    assert_eq!(day_at("2026-12-31T23:30:00Z", 0), "2026-12-31");
    assert_eq!(day_at("2026-12-31T23:30:00Z", 2), "2027-01-01");
    assert_eq!(day_at("2027-01-01T00:30:00Z", -5), "2026-12-31");
    // Either side of the leap day's midnight.
    assert_eq!(day_at("2028-02-28T22:59:59Z", 1), "2028-02-28");
    assert_eq!(day_at("2028-02-28T23:00:00Z", 1), "2028-02-29");
}

#[test]
fn a_today_is_a_leap_day_only_in_a_leap_year() {
    for day in ["2000-02-29", "2028-02-29"] {
        assert!(super::is_day(day), "{day:?} was refused");
    }
    for day in [
        "2026-02-29",
        "2100-02-29",
        "20280229",
        "+002028-02-29",
        "-002026-03-01",
        "-000001-01-01",
    ] {
        assert!(!super::is_day(day), "{day:?} was accepted");
    }
}
