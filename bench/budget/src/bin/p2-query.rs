//! NFR-PRF-05: a query returning 500 rows over the 20k vault, under 100 ms at p95
//! (TC-036, tasks #276 and #242; FR-STR-06, US-11, C-06; ADR-0010, ADR-0019, ADR-0022
//! Amendment 1).
//!
//! One query for each shape class of the lowering. The clock covers what serat-app's
//! `QueryService` does with cached table sizes, on a warm read connection: snapshot,
//! compile against the live registry, bind, run and read every row with its
//! provenance. It composes the two crates itself, because a bench may not link
//! serat-app.
//!
//! The rule (PRD v1.19, ADR-0022 Amendment 1): every shape is held to the limit except
//! one whose plan has a full scan and a rollup that runs before the limit, with an
//! estimate above the warn tier. Such a shape is reported, and the same query without
//! those rollups is held to the limit in its place. The exemption is read from the
//! `Plan` and the estimate, never from the shape's name.
//!
//! `--assert` makes a miss fail the run; without it the figures are reported.
//!
//! ```text
//! cargo run --release -p budget --bin p2-query -- --assert
//! ```

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use budget::{Samples, ensure_vault};
use serat_core::IndexError;
use serat_index::query::{QueryOutcome, ROW_CAP, TableSizes, WARN_WORK};
use serat_index::{Reader, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Context, Plan, compile};

/// NFR-PRF-05, in milliseconds.
const LIMIT_MS: f64 = 100.0;
const WARMUPS: usize = 3;
const ITERATIONS: usize = 50;

struct Shape {
    name: &'static str,
    text: &'static str,
    /// The query without its early rollups, for a shape that may be exempt.
    remainder: Option<&'static str>,
}

const fn shape(name: &'static str, text: &'static str) -> Shape {
    Shape {
        name,
        text,
        remainder: None,
    }
}

const SHAPES: &[Shape] = &[
    shape(
        "typed-range",
        "from type:project where due >= 2000-01-01 select title, due sort due",
    ),
    shape(
        "typed-fields",
        "from type:project select title, status, owner, due, est",
    ),
    shape(
        "all-notes-paged",
        "from notes select title, status, due, owner",
    ),
    shape(
        "all-notes-filtered",
        "from notes where status = \"active\" select title, status sort title",
    ),
    shape("tag", "from #permanent select title, status"),
    shape("folder", "from folder:\"{folder}\" select title, status"),
    shape(
        "open-tasks",
        "from tasks where not done select text, due, note.title sort due",
    ),
    shape(
        "group-by",
        "from notes group by status select status, count()",
    ),
    shape(
        "board-rollup-after-limit",
        "from type:project let n = rollup(out, count) select title, n sort title \
         as board group by status",
    ),
    shape(
        "typed-sort-by-rollup",
        "from type:project let n = rollup(out, count) select title, n sort n desc",
    ),
    shape(
        "all-notes-shown-rollup",
        "from notes let n = rollup(out, count) select title, n sort title",
    ),
    Shape {
        name: "all-notes-sort-by-rollup",
        text: "from notes let n = rollup(out, count) select title, n sort n desc",
        remainder: Some("from notes select title"),
    },
];

/// ADR-0022 Amendment 1 §1 (a) and (b). Clause (c) is the remainder's own gate.
fn exempt(plan: &Plan, estimate: u64) -> bool {
    plan.full_scan && plan.rollups.iter().any(|r| !r.after_limit) && estimate > WARN_WORK
}

struct Ran {
    rows: usize,
    estimate: u64,
    plan: Plan,
}

fn once(reader: &Reader, sizes: &TableSizes, text: &str) -> Result<Ran, IndexError> {
    reader.snapshot(|snapshot| {
        let types = snapshot.types()?;
        let stale = snapshot.stale_types()?;
        let context = Context {
            schema: &types,
            stale: &stale,
            today: "2026-03-01",
            this_note: None,
            row_cap: ROW_CAP,
        };
        let failed = |message: String| IndexError::Sqlite { message };
        let compiled = compile(text, &context).map_err(|e| failed(format!("{text}: {e:?}")))?;
        match snapshot.run(&compiled.statement(), sizes)? {
            QueryOutcome::Rows { rows, work } => Ok(Ran {
                rows: rows.rows.len(),
                estimate: work,
                plan: compiled.plan.clone(),
            }),
            other => Err(failed(format!("{text}: {other:?}"))),
        }
    })
}

/// Time one shape and print its line. Returns the p95 and whether it is exempt.
fn timed(
    reader: &Reader,
    sizes: &TableSizes,
    name: &str,
    text: &str,
) -> Result<(f64, bool), String> {
    let run = || once(reader, sizes, text).map_err(|e| e.to_string());
    for _ in 0..WARMUPS {
        run()?;
    }
    let mut samples = Samples::new();
    let mut last = run()?;
    for _ in 0..ITERATIONS {
        let started = Instant::now();
        last = run()?;
        samples.push(started.elapsed());
    }
    let exempt = exempt(&last.plan, last.estimate);
    let p95 = samples.percentile(0.95);
    println!(
        "{name:26} p50 {:7.1} ms  p95 {p95:7.1} ms  rows {:3}  estimate {:8}  exempt {:3}  {text}",
        samples.percentile(0.5),
        last.rows,
        last.estimate,
        if exempt { "yes" } else { "no" },
    );
    Ok((p95, exempt))
}

/// Every shape, then the names that are held to the limit and miss it.
fn measure_all(work: &Path, assert: bool) -> Result<(), String> {
    let conn = schema::open(&index_path(work)).map_err(|e| e.to_string())?;
    let folder: String = conn
        .query_row(
            "SELECT substr(path, 1, instr(path, '/') - 1) FROM notes
              WHERE instr(path, '/') > 1 GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    drop(conn);
    let reader = Reader::open(&index_path(work)).map_err(|e| e.to_string())?;
    let sizes = reader
        .snapshot(|s| s.table_sizes())
        .map_err(|e| e.to_string())?;
    println!(
        "notes {}, fields {}, tasks {}, links {}",
        sizes.notes, sizes.fields, sizes.tasks, sizes.links
    );
    let mut counting = Samples::new();
    for _ in 0..ITERATIONS {
        let started = Instant::now();
        reader
            .snapshot(|s| s.table_sizes())
            .map_err(|e| e.to_string())?;
        counting.push(started.elapsed());
    }
    println!(
        "table sizes (cached by the caller, not in the figures below): p50 {:.1} ms, p95 {:.1} ms",
        counting.percentile(0.5),
        counting.percentile(0.95)
    );

    let mut gated = 0;
    let mut misses = Vec::new();
    let mut judge = |name: String, p95: f64| {
        gated += 1;
        if p95 > LIMIT_MS {
            misses.push(format!("{name} p95 {p95:.1} ms"));
        }
    };
    for shape in SHAPES {
        let text = shape.text.replace("{folder}", &folder);
        let (p95, exempt) = timed(&reader, &sizes, shape.name, &text)?;
        if !exempt {
            judge(shape.name.to_owned(), p95);
        }
        match shape.remainder {
            Some(rest) => {
                let name = format!("{}-remainder", shape.name);
                let (p95, still) = timed(&reader, &sizes, &name, rest)?;
                if still {
                    return Err(format!("{name} is itself exempt, so nothing gates it"));
                }
                judge(name, p95);
            }
            None if exempt => {
                return Err(format!(
                    "{} is exempt and has no remainder to gate (ADR-0022 Amendment 1 (c))",
                    shape.name
                ));
            }
            None => {}
        }
    }

    if misses.is_empty() {
        println!("NFR-PRF-05: {gated} gated shapes, every p95 <= {LIMIT_MS} ms");
        return Ok(());
    }
    let report = format!(
        "NFR-PRF-05: {} of {gated} gated shapes over {LIMIT_MS} ms: {}",
        misses.len(),
        misses.join("; ")
    );
    if assert {
        Err(report)
    } else {
        println!("{report} (reported, not asserted: no --assert)");
        Ok(())
    }
}

fn run() -> Result<(), String> {
    let assert = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--assert" => true,
        other => return Err(format!("unknown arguments {other:?}; expected --assert")),
    };
    let vault = ensure_vault("20k")?;
    let work = std::env::temp_dir().join(format!("p2-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let source = serat_vault::Vault::open(&vault.path).map_err(|e| e.to_string())?;
    rebuild(&source, &CommonMarkParser, &vault.path, &work).map_err(|e| e.to_string())?;

    let measured = measure_all(&work, assert);
    let _ = std::fs::remove_dir_all(&work);
    measured
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("p2-query: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use serat_core::{SchemaProvider, TypeSpec};
    use serat_sq::{Context, compile};

    use super::*;

    struct NoTypes;

    impl SchemaProvider for NoTypes {
        fn type_spec(&self, _: &str) -> Option<&TypeSpec> {
            None
        }
        fn spec_hash(&self, _: &str) -> Option<&str> {
            None
        }
        fn type_specs(&self) -> Vec<&TypeSpec> {
            Vec::new()
        }
    }

    /// NFR-PRF-05, ADR-0022 Amendment 1: the warning alone never exempts, and nor
    /// does a full scan whose rollup runs after the limit.
    #[test]
    fn only_a_full_scan_with_an_early_rollup_over_the_warn_tier_is_exempt() {
        let plan = |text: &str| {
            compile(
                text,
                &Context {
                    schema: &NoTypes,
                    stale: &[],
                    today: "2026-03-01",
                    this_note: None,
                    row_cap: ROW_CAP,
                },
            )
            .expect(text)
            .plan
        };
        let early = plan("from notes let n = rollup(out, count) select title, n sort n desc");
        assert!(exempt(&early, WARN_WORK + 1));
        assert!(!exempt(&early, WARN_WORK));
        let shown = plan("from notes let n = rollup(out, count) select title, n sort title");
        assert!(!exempt(&shown, WARN_WORK + 1));
        assert!(!exempt(&plan("from notes select title"), WARN_WORK + 1));
        let narrowed =
            plan("from folder:\"a\" let n = rollup(out, count) select title, n sort n desc");
        assert!(!exempt(&narrowed, WARN_WORK + 1));
    }
}
