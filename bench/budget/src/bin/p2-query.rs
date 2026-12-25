//! SQ queries of up to 500 rows on the indexed 20k vault (TC-036, task #276;
//! NFR-PRF-05: under 100 ms p95). Reports, gates nothing: the gating job is #242.
//!
//! The clock covers what serat-app's `QueryService` does with cached table sizes, on a
//! warm read connection: snapshot, compile against the live registry, bind, run and
//! read every row with its provenance. It composes the two crates itself, because a
//! bench may not link serat-app.
//!
//! ```text
//! cargo run --release -p budget --bin p2-query
//! ```

use std::process::ExitCode;
use std::time::Instant;

use budget::{Samples, ensure_vault};
use serat_core::IndexError;
use serat_index::query::{QueryOutcome, ROW_CAP, TableSizes};
use serat_index::{Reader, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Context, compile};

const ITERATIONS: usize = 50;

fn once(reader: &Reader, sizes: &TableSizes, text: &str) -> Result<(usize, u64), IndexError> {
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
            QueryOutcome::Rows { rows, work } => Ok((rows.rows.len(), work)),
            other => Err(failed(format!("{text}: {other:?}"))),
        }
    })
}

fn run() -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let work = std::env::temp_dir().join(format!("p2-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let source = serat_vault::Vault::open(&vault.path).map_err(|e| e.to_string())?;
    rebuild(&source, &CommonMarkParser, &vault.path, &work).map_err(|e| e.to_string())?;

    let measured = (|| -> Result<(), String> {
        let conn = schema::open(&index_path(&work)).map_err(|e| e.to_string())?;
        let one = |sql: &str| -> Result<String, String> {
            conn.query_row(sql, [], |r| r.get(0))
                .map_err(|e| format!("{sql}: {e}"))
        };
        let tag = one(
            "SELECT val_text FROM fields WHERE key = 'tags' AND on_task = 0
                        GROUP BY val_text ORDER BY count(*) DESC LIMIT 1",
        )?;
        let folder = one("SELECT substr(path, 1, instr(path, '/') - 1) FROM notes
              WHERE instr(path, '/') > 1 GROUP BY 1 ORDER BY count(*) DESC LIMIT 1")?;
        drop(conn);

        let queries = [
            "from type:project select title, status, owner, due, est".to_owned(),
            "from type:project where due >= 2026-01-01 select title, due sort due".to_owned(),
            "from notes select title, status, due, owner".to_owned(),
            "from notes where status = \"active\" select title, status sort title".to_owned(),
            format!("from #{tag} select title, status"),
            format!("from folder:\"{folder}\" select title, status"),
            "from tasks where not done select text, due, note.title sort due".to_owned(),
            "from type:project let n = rollup(out, count) select title, n sort n desc".to_owned(),
            "from notes let n = rollup(out, count) select title, n sort title".to_owned(),
            "from notes let n = rollup(out, count) select title, n sort n desc".to_owned(),
        ];
        let reader = Reader::open(&index_path(&work)).map_err(|e| e.to_string())?;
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
            "table sizes: p50 {:.1} ms, p95 {:.1} ms",
            counting.percentile(0.5),
            counting.percentile(0.95)
        );
        for text in &queries {
            let mut samples = Samples::new();
            let (mut rows, mut estimate) =
                once(&reader, &sizes, text).map_err(|e| e.to_string())?;
            for _ in 0..ITERATIONS {
                let started = Instant::now();
                (rows, estimate) = once(&reader, &sizes, text).map_err(|e| e.to_string())?;
                samples.push(started.elapsed());
            }
            println!(
                "p50 {:7.1} ms  p95 {:7.1} ms  rows {rows:3}  estimate {estimate:8}  {text}",
                samples.percentile(0.5),
                samples.percentile(0.95),
            );
        }
        Ok(())
    })();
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
