//! The executor on its own (task #276), with hand-written statements: the refusals
//! serat-app's conformance test cannot reach, because no query of a small fixture is
//! costly and none is compiled against an old declaration.

mod support;

use std::path::Path;

use serat_core::query::{Column, ColumnKind, Deps, Plan, SourceKind, Statement, View, ViewKind};
use serat_index::query::{QueryOutcome, REFUSE_WORK, TableSizes, Value, WARN_WORK};
use serat_index::{Reader, index_path, rebuild};
use support::{LineParser, vault_fixture};

#[test]
fn a_statement_is_refused_unrun_when_costly_or_out_of_date() {
    let dir = tempfile::tempdir().expect("temp");
    rebuild(
        &vault_fixture(),
        &LineParser::default(),
        Path::new("/vault"),
        dir.path(),
    )
    .expect("rebuild");
    let reader = Reader::open(&index_path(dir.path())).expect("reader");
    let columns = [Column {
        name: "c1".to_owned(),
        heading: "n".to_owned(),
        kind: ColumnKind::Num,
        anchor: false,
    }];
    let plan = Plan {
        source: SourceKind::All,
        tables: vec!["notes"],
        indexes: Vec::new(),
        full_scan: true,
        early_pivots: 0,
        late_pivots: 0,
        per_note: false,
        probes: 0,
        rollups: Vec::new(),
        stages: 0,
        row_cap: 501,
    };
    let current = Deps::default();
    let statement = |sql: &'static str, deps: &Deps, sizes: &TableSizes| {
        reader
            .snapshot(|snapshot| {
                snapshot.run(
                    &Statement {
                        sql,
                        params: &[],
                        columns: &columns,
                        view: View {
                            kind: ViewKind::Table,
                            grouped: false,
                            group_kind: None,
                            dated: false,
                        },
                        plan: &plan,
                        deps,
                    },
                    sizes,
                )
            })
            .expect("run")
    };
    let sizes = reader
        .snapshot(|snapshot| snapshot.table_sizes())
        .expect("sizes");
    assert_eq!((sizes.notes, sizes.tasks, sizes.links), (3, 1, 2));
    assert_eq!(sizes.by_type.get("project"), Some(&1));

    match statement("SELECT count(*) AS c1 FROM notes", &current, &sizes) {
        QueryOutcome::Rows { rows, work } => {
            assert_eq!(rows.rows[0].cells[0].value, Value::Num(3.0));
            assert_eq!(rows.rows[0].source, None);
            assert!(work <= WARN_WORK);
        }
        other => panic!("{other:?}"),
    }

    // A statement that would write is refused, whoever hands it over.
    let writes = reader.snapshot(|snapshot| {
        snapshot.run(
            &Statement {
                sql: "DELETE FROM notes",
                params: &[],
                columns: &[],
                view: View {
                    kind: ViewKind::Table,
                    grouped: false,
                    group_kind: None,
                    dated: false,
                },
                plan: &plan,
                deps: &current,
            },
            &sizes,
        )
    });
    assert!(
        matches!(&writes, Err(e) if e.to_string().contains("would write")),
        "{writes:?}"
    );

    // Not run: the text is not even SQL.
    let huge = TableSizes {
        notes: REFUSE_WORK + 1,
        ..sizes.clone()
    };
    assert_eq!(
        statement("not sql", &current, &huge),
        QueryOutcome::Expensive {
            work: REFUSE_WORK + 1
        }
    );
    let changed = Deps {
        types: vec![("project".to_owned(), Some("an old hash".to_owned()))],
        ..Deps::default()
    };
    assert_eq!(
        statement("not sql", &changed, &sizes),
        QueryOutcome::Changed("project".to_owned())
    );
}
