//! Inline-field extraction on the parse step (task #240; FR-STR-04, NFR-PRF-03,
//! NFR-PRF-04). Reports, gates nothing: the budgets that include this step are
//! `prf04-full-rebuild` and `prf03-save-to-index`.
//!
//! Two subjects, one thread, files read before the clock starts:
//!
//! * every Markdown note of the vault through the parser, as the rebuild's pool does;
//! * one 5,000-line note with a field on every line, as the save path would meet it at
//!   its worst;
//! * one item with 5,000 child items followed by 5,000 field lines of its own, where
//!   finding a field's innermost block must not walk the children again;
//! * 4,000 link reference definitions with text directly after them, which are found
//!   one at a time and must not be re-read for each.
//!
//! ```text
//! cargo run --release -p budget --bin p2-inline-fields
//! ```

use std::hint::black_box;
use std::process::ExitCode;
use std::time::Instant;

use budget::{Samples, ensure_vault};
use serat_core::{FieldSource, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

const ITERATIONS: usize = 5;

fn markdown_under(dir: &std::path::Path, out: &mut Vec<Vec<u8>>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            markdown_under(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(std::fs::read(path)?);
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let mut notes = Vec::new();
    markdown_under(&vault.path, &mut notes).map_err(|e| e.to_string())?;
    let parser = CommonMarkParser::new();
    let path = VaultPath::new("note.md").map_err(|e| e.to_string())?;

    let mut totals = Samples::new();
    let mut inline = 0;
    for _ in 0..ITERATIONS {
        inline = 0;
        let started = Instant::now();
        for bytes in &notes {
            let parsed = parser.parse(&path, bytes).map_err(|e| e.to_string())?;
            inline += parsed
                .fields
                .iter()
                .filter(|f| f.source == FieldSource::Inline)
                .count();
            black_box(parsed);
        }
        totals.push(started.elapsed());
    }
    println!(
        "parse, {} notes of the 20k vault, 1 thread: median {:.0} ms, min {:.0} ms (n={ITERATIONS}); {inline} inline fields",
        notes.len(),
        totals.median(),
        totals.min(),
    );

    let dense: String = (0..5_000)
        .map(|i| match i % 4 {
            0 => format!("key-{i}:: value {i}\n"),
            1 => format!("- [ ] ship it [due:: 2026-01-09] (owner:: [[Ann]]) {i}\n"),
            2 => format!("prose with `code` and [a link](x.md) then [k:: {i}]\n"),
            _ => format!("- plain bullet {i}\n"),
        })
        .collect();
    let mut one = Samples::new();
    for _ in 0..50 {
        let started = Instant::now();
        black_box(
            parser
                .parse(&path, dense.as_bytes())
                .map_err(|e| e.to_string())?,
        );
        one.push(started.elapsed());
    }
    println!(
        "parse, one dense 5,000-line note: median {:.1} ms, p95 {:.1} ms (n=50)",
        one.median(),
        one.percentile(0.95),
    );
    let children = format!(
        "- parent\n{}\n{}",
        "  - child\n".repeat(5_000),
        "  k:: v\n".repeat(5_000)
    );
    let mut one = Samples::new();
    for _ in 0..20 {
        let started = Instant::now();
        black_box(
            parser
                .parse(&path, children.as_bytes())
                .map_err(|e| e.to_string())?,
        );
        one.push(started.elapsed());
    }
    println!(
        "parse, 5,000 children then 5,000 parent fields: median {:.1} ms (n=20)",
        one.median(),
    );
    let definitions: String = (0..4_000)
        .map(|i| format!("[r{i}]: u\n"))
        .chain(["text\n".to_owned()])
        .collect();
    let started = Instant::now();
    black_box(
        parser
            .parse(&path, definitions.as_bytes())
            .map_err(|e| e.to_string())?,
    );
    println!(
        "parse, 4,000 definitions then text: {:.1} ms (n=1)",
        started.elapsed().as_secs_f64() * 1e3
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("p2-inline-fields: {error}");
            ExitCode::FAILURE
        }
    }
}
