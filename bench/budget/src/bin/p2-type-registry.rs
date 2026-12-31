//! A type-note edit on the indexed 20k vault (task #240; FR-STR-02, NFR-PRF-03;
//! ADR-0021 "Tested against"). Reports, gates nothing.
//!
//! The largest type's note is rewritten between its own declaration and one in which
//! every typed field changes, so each edit re-coerces that type's rows. Two clocks,
//! both from the call that indexes the type note:
//!
//! * until every note of the type is re-coerced and its mark is gone (FR-STR-02: 1 s);
//! * a note save queued directly behind it, from its own call until committed
//!   (NFR-PRF-03: 50 ms, the index part of it).
//!
//! It first times the two reads behind the IPC commands of task #370 (FR-STR-01,
//! FR-EDT-05) on the same index, warm: `type_registry`, and `note_check` of the note
//! with the most field rows of the largest type and of the note with the most warnings
//! among 500 of its notes. The last of these is timed once more with the opening of a
//! read connection, which the command does on every call.
//!
//! The vault is left as it was found.
//!
//! ```text
//! cargo run --release -p budget --bin p2-type-registry
//! ```

use std::process::ExitCode;
use std::sync::mpsc::channel;
use std::time::Instant;

use budget::{Samples, ensure_vault};
use serat_core::{IndexWriter, VaultPath};
use serat_index::{CommitObserver, IndexHandle, Reader, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;

const ITERATIONS: usize = 20;
const READS: usize = 500;

/// Time `note_check` and `type_registry` (report-only).
fn reads(index: &std::path::Path, type_name: &str) -> Result<(), String> {
    let reader = Reader::open(index).map_err(|e| e.to_string())?;
    let conn = schema::open(index).map_err(|e| e.to_string())?;
    let most_fields: String = conn
        .query_row(
            "SELECT n.path FROM notes n JOIN fields f ON f.note_id = n.id
              WHERE n.type = ?1 GROUP BY n.id ORDER BY count(*) DESC, n.path LIMIT 1",
            [type_name],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let sample: Vec<String> = conn
        .prepare("SELECT path FROM notes WHERE type = ?1 ORDER BY path LIMIT 500")
        .and_then(|mut s| {
            s.query_map([type_name], |r| r.get(0))
                .and_then(Iterator::collect)
        })
        .map_err(|e| e.to_string())?;
    let warnings = |path: &str| {
        reader
            .note_check(path)
            .map_err(|e| e.to_string())
            .map(|found| found.map_or(0, |found| found.total))
    };
    let mut most_wrong = (0, most_fields.clone());
    for path in sample {
        let total = warnings(&path)?;
        if total > most_wrong.0 {
            most_wrong = (total, path);
        }
    }
    let report = |label: String, read: &dyn Fn() -> Result<(), String>| {
        read()?;
        let mut samples = Samples::new();
        for _ in 0..READS {
            let started = Instant::now();
            read()?;
            samples.push(started.elapsed());
        }
        println!(
            "{label}: p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms (n={READS})",
            samples.percentile(0.5),
            samples.percentile(0.95),
            samples.max(),
        );
        Ok::<(), String>(())
    };
    let types = reader.type_registry().map_err(|e| e.to_string())?;
    report(
        format!("type_registry, {} types", types.types.len()),
        &|| {
            reader
                .type_registry()
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
    )?;
    for (what, path) in [
        ("most fields", &most_fields),
        ("most warnings", &most_wrong.1),
    ] {
        let total = warnings(path)?;
        report(
            format!("note_check, {what} ({path}, {total} warnings)"),
            &|| warnings(path).map(|_| ()),
        )?;
    }
    report(
        format!("open + note_check, most warnings ({})", most_wrong.1),
        &|| {
            Reader::open(index)
                .and_then(|reader| reader.note_check(&most_wrong.1))
                .map(|_| ())
                .map_err(|e| e.to_string())
        },
    )?;
    Ok(())
}

/// The same fields as the generator's, each declared as `kinds` says.
fn declaration(original: &str, kinds: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut field = "";
    for line in original.lines() {
        if let Some(name) = line.trim_start().strip_prefix("- name: ") {
            field = name;
        }
        match kinds.iter().find(|(name, _)| *name == field) {
            Some((_, kind)) if line.trim_start().starts_with("type:") && line.starts_with(' ') => {
                out.push_str(&format!("    type: {kind}"));
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

fn run() -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let work = std::env::temp_dir().join(format!("p2-type-registry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let source = serat_vault::Vault::open(&vault.path).map_err(|e| e.to_string())?;
    rebuild(&source, &CommonMarkParser, &vault.path, &work).map_err(|e| e.to_string())?;

    let conn = schema::open(&index_path(&work)).map_err(|e| e.to_string())?;
    let (name, type_path, notes, rows): (String, String, i64, i64) = conn
        .query_row(
            "SELECT t.name, tn.path, count(DISTINCT n.id), count(*)
               FROM types t JOIN notes tn ON tn.id = t.note_id
               JOIN notes n ON n.type = t.name JOIN fields f ON f.note_id = n.id
              WHERE t.active = 1 GROUP BY t.name ORDER BY count(*) DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| e.to_string())?;
    let small: String = conn
        .query_row(
            "SELECT path FROM notes WHERE kind = 'note' AND type IS NULL ORDER BY path LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    drop(conn);
    println!("largest type `{name}` ({type_path}): {notes} notes, {rows} field rows");
    reads(&index_path(&work), &name)?;

    let file = vault.path.join(&type_path);
    let original = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let one = declaration(&original, &[("due", "text")]);
    let all = declaration(
        &original,
        &[
            ("status", "number"),
            ("owner", "number"),
            ("due", "text"),
            ("est", "text"),
            ("tags", "text"),
        ],
    );

    let (committed, commits) = channel();
    let observer = CommitObserver::new(move |batch| {
        let _ = committed.send(batch.paths);
    });
    let handle = IndexHandle::open_observed(&work, Some(observer)).map_err(|e| e.to_string())?;
    let writer = handle.writer();
    let type_path = VaultPath::new(&type_path).map_err(|e| e.to_string())?;
    let small = VaultPath::new(&small).map_err(|e| e.to_string())?;
    let apply = |path: &VaultPath| {
        handle
            .apply(&source, &CommonMarkParser, &source, path)
            .map_err(|e| e.to_string())
    };
    let measured = (|| -> Result<(), String> {
        for (label, edited) in [("one field", &one), ("all fields", &all)] {
            let mut visible = Samples::new();
            let mut behind = Samples::new();
            for i in 0..ITERATIONS * 2 {
                let content = if i % 2 == 0 { edited } else { &original };
                std::fs::write(&file, content).map_err(|e| e.to_string())?;
                let started = Instant::now();
                apply(&type_path)?;
                if i < ITERATIONS {
                    writer.flush().map_err(|e| e.to_string())?;
                    visible.push(started.elapsed());
                } else {
                    while commits.try_recv().is_ok() {}
                    let saving = Instant::now();
                    apply(&small)?;
                    // Not a flush: a flush would wait for the re-coercion too.
                    loop {
                        let paths = commits.recv().map_err(|e| e.to_string())?;
                        if paths.contains(&small) {
                            break;
                        }
                    }
                    behind.push(saving.elapsed());
                    writer.flush().map_err(|e| e.to_string())?;
                }
            }
            println!(
                "{label}: visible median {:.1} ms, max {:.1} ms; save queued behind median {:.1} ms, max {:.1} ms (n={ITERATIONS})",
                visible.median(),
                visible.max(),
                behind.median(),
                behind.max(),
            );
        }
        Ok(())
    })();
    std::fs::write(&file, &original).map_err(|e| e.to_string())?;
    drop(handle);
    let _ = std::fs::remove_dir_all(&work);
    measured
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("p2-type-registry: {error}");
            ExitCode::FAILURE
        }
    }
}
