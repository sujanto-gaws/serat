//! The executor on its own (task #276), with hand-written statements: the refusals
//! serat-app's conformance test cannot reach, because no query of a small fixture is
//! costly and none is compiled against an old declaration.

mod support;

use std::path::Path;

use serat_core::ByteRange;
use serat_core::query::{
    Column, ColumnKind, Deps, Param, Plan, RollupPlan, SourceKind, SourceRows, Statement, View,
    ViewKind,
};
use serat_index::query::{QueryOutcome, REFUSE_WORK, TableSizes, Value, WARN_WORK};
use serat_index::{Reader, index_path, rebuild};
use support::{FakeVault, LineParser, vault_fixture};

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
        source_rows: SourceRows::All,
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

/// The source is priced by the rows it selects, not as every note (task #301). The
/// sizes are the 20k vault's; the counts come from the index.
#[test]
fn a_folder_or_link_source_is_priced_by_its_own_rows() {
    let mut files: Vec<(String, String)> = (0..10)
        .map(|i| (format!("small/{i}.md"), "text\n".to_owned()))
        .collect();
    // Neighbours of the range on both sides.
    files.push(("small.md".to_owned(), "text\n".to_owned()));
    files.push(("small0/a.md".to_owned(), "text\n".to_owned()));
    files.push(("hub.md".to_owned(), "text\n".to_owned()));
    for i in 0..3 {
        files.push((format!("from/{i}.md"), "[[hub]]\n".to_owned()));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let dir = tempfile::tempdir().expect("temp");
    rebuild(
        &FakeVault::with(&files),
        &LineParser::default(),
        Path::new("/vault"),
        dir.path(),
    )
    .expect("rebuild");
    let reader = Reader::open(&index_path(dir.path())).expect("reader");
    let sizes = TableSizes {
        notes: 20_000,
        links: 220_000,
        tasks: 80_000,
        ..TableSizes::default()
    };
    let params = [(
        ":link1".to_owned(),
        Param::Link {
            target: "hub".to_owned(),
            span: ByteRange::empty_at(0),
        },
    )];
    // A sum over the links' notes, sorted on: 57 lookups a row at these sizes.
    let price_in = |source_rows: SourceRows, sizes: &TableSizes| {
        let plan = Plan {
            source: SourceKind::Mixed,
            source_rows,
            tables: Vec::new(),
            indexes: Vec::new(),
            full_scan: false,
            early_pivots: 0,
            late_pivots: 0,
            per_note: false,
            probes: 0,
            rollups: vec![RollupPlan {
                out: true,
                tasks: false,
                pivots: 1,
                links_only: false,
                after_limit: false,
                grouped: false,
            }],
            stages: 1,
            row_cap: 501,
        };
        reader
            .snapshot(|snapshot| {
                snapshot.price(
                    &Statement {
                        sql: "",
                        params: &params,
                        columns: &[],
                        view: View {
                            kind: ViewKind::Table,
                            grouped: false,
                            group_kind: None,
                            dated: false,
                        },
                        plan: &plan,
                        deps: &Deps::default(),
                    },
                    sizes,
                )
            })
            .expect("price")
    };
    let price = |source_rows: SourceRows| price_in(source_rows, &sizes);
    let folder = || SourceRows::Folder {
        from: "small/".to_owned(),
        to: "small0".to_owned(),
    };
    let link = || SourceRows::Backlinks(":link1".to_owned());
    let each = 1 + (1 + 11 * 5);

    let whole = price(SourceRows::All);
    assert_eq!(whole, 20_000 * each);
    assert!(whole > WARN_WORK);
    assert_eq!(price(folder()), 10 * each);
    assert!(price(folder()) < WARN_WORK);
    assert_eq!(price(link()), 3 * each);
    assert_eq!(price(SourceRows::And(vec![folder(), link()])), 3 * each);
    assert_eq!(price(SourceRows::Or(vec![folder(), link()])), 13 * each);
    assert_eq!(
        price(SourceRows::Or(vec![folder(), SourceRows::All])),
        whole
    );

    // Many sides: an `and` keeps its smallest once the counting budget is spent, and
    // an `or` stops at every note.
    let many = |of: SourceRows| vec![of; 190];
    assert_eq!(price(SourceRows::And(many(folder()))), 10 * each);
    let few = TableSizes {
        notes: 15,
        links: 165,
        ..sizes.clone()
    };
    assert_eq!(price_in(SourceRows::Or(many(folder())), &few), 15 * each);
    assert_eq!(price_in(SourceRows::And(many(folder())), &few), 10 * each);
}
