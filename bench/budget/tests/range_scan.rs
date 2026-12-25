//! A typed range query over 10,000 notes runs as an indexed range scan in under
//! 100 ms (task #272; FR-STR-05, NFR-PRF-05, TC-036-RANGE, US-11, C-06; ADR-0010,
//! ADR-0019, ADR-0021).
//!
//! The 20k benchmark vault, with 12,000 of its notes retyped to one type that
//! declares a number and a date. Their values are written quoted, so only the
//! declaration can put them in `val_num` and `val_date`. Queries are compiled by
//! serat-sq and the emitted statement is run on the index, as the executor will.
//!
//! The two range subjects use `from notes`, FR-STR-05's case: `EXPLAIN QUERY PLAN`
//! must show a range search on the typed column's index. The same ranges behind
//! `from type:stock` are held to the same limit and may not scan `fields`; which
//! index the planner starts them from depends on the statistics, so it is not pinned.
//! No judged plan may scan `notes` or `fields`.
//!
//! The control, a range on an undeclared text field, is printed and judged by nothing.
//! It is a range search too, on `ix_fields_key_text`, so a time like the typed ones is
//! expected: it shows no typed-against-untyped gain, and it is not the full-scan shape
//! that paging (#280) would have to be judged on.
//!
//! p95 under 100 ms is asserted with `SERAT_BUDGET_ASSERT=1`, which the
//! `prf05-range-scan` job sets; otherwise it is reported. The plan is always
//! asserted. This is one sub-case of TC-036, not the NFR-PRF-05 suite, and not a
//! gate figure.
//!
//! The other test in this binary only reads strings, so nothing loads the machine
//! while this one is timed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use budget::preset;
use rusqlite::{Connection, ToSql, types::Value};
use serat_index::{Reader, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Compiled, Context, Param, compile};
use serat_vault::Vault;

/// NFR-PRF-05, FR-STR-05.
const LIMIT: Duration = Duration::from_millis(100);
/// NFR-PRF-05's row count.
const ROWS: u32 = 500;
const WARMUPS: usize = 3;
const ITERATIONS: usize = 20;
/// Notes given the fields; FR-STR-05 asks for 10,000.
const RETYPED: usize = 12_000;

const TYPE_NOTE: &str = "---
type: type
name: stock
fields:
  - name: price
    type: number
  - name: bought
    type: date
---
";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every Markdown file outside `_types`, `assets` and the dot folders.
fn markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).expect("name");
        if path.is_dir() {
            if !name.starts_with('.') && name != "_types" && name != "assets" {
                markdown(&path, out);
            }
        } else if name.ends_with(".md") {
            out.push(path);
        }
    }
}

/// Make the note a `stock` and give it the three fields, keeping the rest of it.
fn retype(path: &Path, i: usize) {
    let original = std::fs::read_to_string(path).expect("read");
    let (bom, text) = match original.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", original.as_str()),
    };
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // 100 prices; 36 months of 28 days. 37 and 7919 are coprime to the moduli, so
    // neighbouring files do not get neighbouring values.
    let price = i * 37 % 100;
    let day = i * 7919 % (36 * 28);
    let (year, month, day) = (2024 + day / 336, day % 336 / 28 + 1, day % 28 + 1);
    let fields = [
        "type: stock".to_owned(),
        format!("price: \"{price}\""),
        format!("bought: \"{year}-{month:02}-{day:02}\""),
        format!("code: \"{price:02}\""),
    ]
    .join(eol);

    let open = format!("---{eol}");
    let new = match text.strip_prefix(&open) {
        Some(rest) => {
            let mut inside = true;
            let kept: String = rest
                .split_inclusive('\n')
                .filter(|line| {
                    inside &= line.trim_end() != "---";
                    !(inside && line.starts_with("type:"))
                })
                .collect();
            format!("{bom}{open}{fields}{eol}{kept}")
        }
        None => format!("{bom}{open}{fields}{eol}---{eol}{text}"),
    };
    std::fs::write(path, new).expect("write");
}

fn value(param: &Param) -> Value {
    match param {
        Param::Text(s) => Value::Text(s.clone()),
        Param::Num(n) => Value::Real(*n),
        Param::Int(n) => Value::Integer(*n),
        Param::Link { .. } => panic!("no query here links"),
    }
}

/// Run the compiled statement and read every column of every row.
fn run(conn: &Connection, sql: &str, compiled: &Compiled) -> Vec<Vec<Value>> {
    let values: Vec<(&str, Value)> = compiled
        .params
        .iter()
        .map(|(name, p)| (name.as_str(), value(p)))
        .collect();
    let params: Vec<(&str, &dyn ToSql)> = values
        .iter()
        .map(|(name, v)| (*name, v as &dyn ToSql))
        .collect();
    let mut statement = conn.prepare(sql).expect("prepare");
    let columns = statement.column_count();
    let rows = statement
        .query_map(params.as_slice(), |row| {
            (0..columns).map(|i| row.get::<_, Value>(i)).collect()
        })
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    drop(statement);
    rows
}

/// The `detail` column of `EXPLAIN QUERY PLAN`.
fn plan(conn: &Connection, compiled: &Compiled) -> Vec<String> {
    let sql = format!("EXPLAIN QUERY PLAN {}", compiled.sql);
    run(conn, &sql, compiled)
        .into_iter()
        .map(|row| match row.into_iter().nth(3) {
            Some(Value::Text(detail)) => detail,
            other => panic!("plan row without a detail: {other:?}"),
        })
        .collect()
}

/// Whether a plan line walks `notes` (`n`) or `fields` (`x`, `f<k>`) from end to end.
/// `SCAN` does so even `USING INDEX`; a range or a lookup reads `SEARCH`. A scan of a
/// materialised step (`SCAN s`) is not one.
fn full_scan(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("SCAN ") else {
        return false;
    };
    let table = rest.split(' ').next().unwrap_or_default();
    let pivot = table
        .strip_prefix('f')
        .is_some_and(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()));
    pivot || matches!(table, "n" | "x" | "notes" | "fields")
}

#[test]
fn a_scan_of_notes_or_fields_is_refused_even_through_an_index() {
    // Hand-written: each passes a check for the typed index alone.
    let plan = [
        "SCAN n",
        "SEARCH f1 USING INDEX ix_fields_key_num (key=? AND val_num>? AND val_num<?)",
    ];
    assert!(plan.iter().any(|l| full_scan(l)));
    for line in [
        "SCAN f1 USING INDEX ix_fields_key_num",
        "SCAN f12",
        "SCAN x USING COVERING INDEX ix_fields_note_key",
        "SCAN n USING INDEX ix_notes_type",
    ] {
        assert!(full_scan(line), "{line}");
    }
    for line in [
        "SCAN s",
        "SCAN base",
        "SEARCH n USING INTEGER PRIMARY KEY (rowid=?)",
        "MATERIALIZE base",
    ] {
        assert!(!full_scan(line), "{line}");
    }
}

#[test]
fn a_typed_range_over_ten_thousand_notes_is_an_indexed_scan_under_100_ms() {
    let assert_time = std::env::var("SERAT_BUDGET_ASSERT").is_ok_and(|v| v == "1");
    let p = preset("20k").expect("preset");
    let work = TempDir(std::env::temp_dir().join(format!("budget-range-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&work.0);
    let root = work.0.join("vault");
    vaultgen::generate(&vaultgen::Options {
        seed: vaultgen::DEFAULT_SEED,
        notes: p.notes,
        assets: p.assets,
        out: root.clone(),
        manifest: None,
        jobs: None,
        force: true,
        quiet: true,
    })
    .expect("generate");
    let mut notes = Vec::new();
    markdown(&root, &mut notes);
    notes.sort();
    assert!(notes.len() >= RETYPED, "{} notes", notes.len());
    for (i, path) in notes.iter().take(RETYPED).enumerate() {
        retype(path, i);
    }
    std::fs::write(root.join("_types/Stock.md"), TYPE_NOTE).expect("type note");

    let vault = Vault::open(&root).expect("vault");
    let index = work.0.join("index");
    rebuild(&vault, &CommonMarkParser, &root, &index).expect("rebuild");
    let db = index_path(&index);
    let conn = schema::open(&db).expect("open");
    let registry = Reader::open(&db).expect("reader").types().expect("types");

    for (key, column) in [("price", "val_num"), ("bought", "val_date")] {
        // `lit_kind = 'text'`: written quoted, so the declaration put the value there.
        let sql = format!(
            "SELECT count(DISTINCT note_id) FROM fields
              WHERE key = ?1 AND {column} IS NOT NULL AND lit_kind = 'text'"
        );
        let held: i64 = conn.query_row(&sql, [key], |r| r.get(0)).expect("count");
        assert!(held >= 10_000, "{key}: {held} notes coerced");
        println!("{key}: {held} notes hold a typed {column}");
    }

    let context = Context {
        schema: &registry,
        stale: &[],
        today: "2026-06-15",
        this_note: None,
        row_cap: ROWS,
    };
    let number = "price >= 10 and price <= 20";
    let date = "bought >= 2025-03-01 and bought < 2025-07-01";
    // (name, source, condition, selected field, the index the plan must use, judged)
    let cases = [
        (
            "number range",
            "notes",
            number,
            "price",
            Some("ix_fields_key_num"),
            true,
        ),
        (
            "date range",
            "notes",
            date,
            "bought",
            Some("ix_fields_key_date"),
            true,
        ),
        (
            "number range, typed source",
            "type:stock",
            number,
            "price",
            None,
            true,
        ),
        (
            "date range, typed source",
            "type:stock",
            date,
            "bought",
            None,
            true,
        ),
        (
            "control: undeclared text range (indexed)",
            "notes",
            "code >= \"10\" and code <= \"20\"",
            "code",
            None,
            false,
        ),
    ];

    let mut over = Vec::new();
    for (name, source, condition, field, index, judged) in cases {
        let query =
            format!("from {source}\nwhere {condition}\nselect title, {field}\nlimit {ROWS}");
        let compiled = compile(&query, &context).expect("compile");
        let plan = plan(&conn, &compiled);
        println!("{name}: {condition} (from {source})");
        for line in &plan {
            println!("    {line}");
        }
        if judged {
            assert!(!plan.iter().any(|l| full_scan(l)), "{name}: {plan:#?}");
        }
        if let Some(index) = index {
            // `f1 USING INDEX <typed> (key=? AND <column><?` is a range seek.
            let column = index.replace("ix_fields_key_", "val_");
            assert!(
                plan.iter().any(|l| l.starts_with("SEARCH ")
                    && l.contains(index)
                    && (l.contains(&format!("{column}>")) || l.contains(&format!("{column}<")))),
                "{name}: no range search on {index}: {plan:#?}"
            );
        }

        // Compiling is inside the timing: it is part of running a query.
        let once = || {
            let started = Instant::now();
            let compiled = compile(&query, &context).expect("compile");
            let rows = run(&conn, &compiled.sql, &compiled).len();
            (started.elapsed(), rows)
        };
        for _ in 0..WARMUPS {
            once();
        }
        let mut times = Vec::with_capacity(ITERATIONS);
        for _ in 0..ITERATIONS {
            let (took, rows) = once();
            assert_eq!(rows, ROWS as usize, "{name}: a full page");
            times.push(took);
        }
        times.sort();
        let p50 = times[(ITERATIONS - 1) / 2];
        let p95 = times[(ITERATIONS * 95).div_ceil(100) - 1];
        let verdict = match (judged, assert_time) {
            (false, _) => "not judged",
            (true, false) => "REPORT-ONLY",
            (true, true) if p95 < LIMIT => "PASS",
            (true, true) => "FAIL",
        };
        println!("{name}: {ROWS} rows, p50 {p50:?}, p95 {p95:?}, limit {LIMIT:?}: {verdict}");
        if judged && p95 >= LIMIT {
            over.push(format!("{name}: p95 {p95:?}"));
        }
    }
    if assert_time {
        assert!(over.is_empty(), "over {LIMIT:?}: {over:?}");
    }
}
