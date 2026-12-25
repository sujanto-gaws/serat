//! The extraction path below the queue, over the 20k vault's assets (task #256;
//! NFR-PRF-09, FR-BIN-08). Reports, gates nothing: NFR-PRF-09's unit ends at the
//! commit to the index, which arrives with the queue (#260), and its threshold with
//! the first real workers (#257, #242).
//!
//! Over the vault the worker is the test child, which parses nothing: it confines
//! itself, reads and hashes the file and answers with one block for each line. So
//! those figures are the supervisor's floor (spawn, confinement, the pipe, checking,
//! the cache write), not a parser's cost. The generated assets are not real documents,
//! so each real worker has an arm of its own, cold and warm: PDF (#257) over a
//! three-page fixture, CSV (#292) over 20,000 generated rows.
//!
//! Arms: cold (empty cache) one asset at a time; warm (full cache, "cache read
//! time"); cold again with four supervising threads. PNG and JPEG have no extractor.
//!
//! ```text
//! cargo run --release -p budget --bin p2-extraction
//! ```

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use budget::{Samples, Statistic, ensure_vault};
use serat_core::{
    AssetExtractor, AssetLocator, ContentHash, ExtractionOutcome, VaultError, VaultPath,
};
use serat_extract::Extractor;
use serat_extract::contract::{Format, Limits};

struct Root(PathBuf);

impl AssetLocator for Root {
    fn locate(&self, path: &VaultPath) -> Result<PathBuf, VaultError> {
        Ok(self.0.join(path.as_str()))
    }
}

struct Asset {
    path: VaultPath,
    hash: ContentHash,
    bytes: u64,
}

fn assets_under(root: &Path, dir: &Path, out: &mut Vec<Asset>) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(io)?
        .collect::<Result<_, _>>()
        .map_err(io)?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type().map_err(io)?.is_dir() {
            assets_under(root, &path, out)?;
        } else if path.extension().is_some_and(|e| e != "md") {
            let bytes = std::fs::read(&path).map_err(io)?;
            let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
            out.push(Asset {
                path: VaultPath::new(relative.to_string_lossy()).map_err(|e| e.to_string())?,
                hash: ContentHash::from_bytes(*blake3::hash(&bytes).as_bytes()),
                bytes: bytes.len() as u64,
            });
        }
    }
    Ok(())
}

const PDF: &[u8] =
    include_bytes!("../../../../crates/serat-extract-worker/tests/fixtures/three-pages.pdf");

/// Rows of the CSV arm's file, about 1 MiB.
const CSV_ROWS: usize = 20_000;

/// Runs of each real worker's arm, each with an empty cache.
const WORKER_RUNS: usize = 100;

/// A worker binary, built in release like this binary.
fn worker(name: &str) -> Result<PathBuf, String> {
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "serat-extract-worker", "--bin"])
        .arg(name)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("{name} did not build"));
    }
    // Beside this binary, in the same profile's directory.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = me.with_file_name(name);
    child
        .is_file()
        .then_some(child)
        .ok_or_else(|| "run this bin with --release".to_owned())
}

/// Extract one asset and drain its blocks. `None` if nothing claims it.
fn one(extractor: &Extractor, asset: &Asset) -> Result<Option<f64>, String> {
    let started = Instant::now();
    match extractor.extract(&asset.path, asset.hash) {
        ExtractionOutcome::Extracted { blocks, .. } => {
            for block in blocks {
                std::hint::black_box(block.map_err(|e| e.to_string())?);
            }
            Ok(Some(started.elapsed().as_secs_f64() * 1e3))
        }
        ExtractionOutcome::Unavailable => Ok(None),
        other => Err(format!("{}: {other:?}", asset.path.as_str())),
    }
}

fn serial(arm: &str, extractor: &Extractor, assets: &[Asset]) -> Result<(), String> {
    let started = Instant::now();
    let mut unavailable = 0;
    for format in Format::ALL {
        let mut samples = Samples::new();
        let (mut bytes, mut millis, mut count) = (0, 0.0, 0);
        for asset in assets
            .iter()
            .filter(|a| a.path.as_str().ends_with(&format!(".{}", format.as_str())))
        {
            if let Some(ms) = one(extractor, asset)? {
                samples.push(std::time::Duration::from_secs_f64(ms / 1e3));
                bytes += asset.bytes;
                millis += ms;
                count += 1;
            }
        }
        if count > 0 {
            println!(
                "{arm} {}: {count} assets, {bytes} bytes, p50 {:.2} ms, p95 {:.2} ms, {:.2} MiB/s",
                format.as_str(),
                samples.median(),
                samples.statistic(Statistic::P95),
                bytes as f64 / (1024.0 * 1024.0) / (millis / 1e3),
            );
        }
    }
    let total = started.elapsed();
    for asset in assets {
        let name = asset.path.as_str();
        if name.ends_with(".png") || name.ends_with(".jpg") {
            unavailable += usize::from(one(extractor, asset)?.is_none());
        }
    }
    println!(
        "{arm}: {} assets, {unavailable} with no extractor, {:.0} ms",
        assets.len(),
        total.as_secs_f64() * 1e3
    );
    Ok(())
}

/// A real worker over one file: spawn to cache entry, then the entry read.
fn worker_arm(scratch: &Path, format: Format, content: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let format_name = format.as_str();
    let binary = worker(&format.worker_name())?;
    let workers = binary.parent().ok_or("no directory")?.to_path_buf();
    let vault = scratch.join(format!("{format_name}-vault"));
    let name = format!("fixture.{format_name}");
    std::fs::create_dir_all(&vault).map_err(io)?;
    std::fs::write(vault.join(&name), content).map_err(io)?;
    let asset = Asset {
        path: VaultPath::new(name).map_err(|e| e.to_string())?,
        hash: ContentHash::from_bytes(*blake3::hash(content).as_bytes()),
        bytes: content.len() as u64,
    };
    let (mut cold, mut warm) = (Samples::new(), Samples::new());
    for run in 0..WORKER_RUNS {
        let extractor = Extractor::new(
            workers.clone(),
            scratch.join(format!("{format_name}-{run}")),
            Arc::new(Root(vault.clone())),
            Limits::default(),
        )
        .map_err(io)?;
        for samples in [&mut cold, &mut warm] {
            let ms = one(&extractor, &asset)?.ok_or("the worker is not claimed")?;
            samples.push(std::time::Duration::from_secs_f64(ms / 1e3));
        }
    }
    for (arm, samples) in [("cold", &cold), ("warm", &warm)] {
        println!(
            "{format_name} worker, {arm}: {} bytes, {WORKER_RUNS} runs, p50 {:.2} ms, p95 {:.2} ms",
            asset.bytes,
            samples.median(),
            samples.statistic(Statistic::P95),
        );
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let mut assets = Vec::new();
    assets_under(&vault.path, &vault.path.join("assets"), &mut assets)?;
    let child = worker("serat-extract-spike")?;

    // Outside the vault, so a run leaves it as it found it.
    let scratch = std::env::temp_dir().join(format!("serat-p2-extraction-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let workers = scratch.join("ok");
    std::fs::create_dir_all(&workers).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    for format in Format::ALL {
        std::os::unix::fs::symlink(&child, workers.join(format.worker_name()))
            .map_err(|e| e.to_string())?;
    }
    let extractor = |cache: &str| {
        Extractor::new(
            workers.clone(),
            scratch.join(cache),
            Arc::new(Root(vault.path.clone())),
            Limits::default(),
        )
        .map_err(|e| e.to_string())
    };

    let serially = extractor("serial")?;
    serial("cold", &serially, &assets)?;
    serial("warm", &serially, &assets)?;

    let four = extractor("four")?;
    let next = AtomicUsize::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| {
        let work = || -> Result<(), String> {
            while let Some(asset) = assets.get(next.fetch_add(1, Ordering::Relaxed)) {
                one(&four, asset)?;
            }
            Ok(())
        };
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        threads
            .into_iter()
            .try_for_each(|t| t.join().map_err(|_| "a thread panicked".to_owned())?)
    })?;
    println!(
        "cold, 4 threads: {} assets, {:.0} ms",
        assets.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    worker_arm(&scratch, Format::Pdf, PDF)?;
    let csv = "2026-01-02,a description of a purchase,42.50,paid\n".repeat(CSV_ROWS);
    worker_arm(&scratch, Format::Csv, csv.as_bytes())?;
    std::fs::remove_dir_all(&scratch).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    if !cfg!(target_os = "linux") {
        println!("skipped: a worker can only be confined on Linux so far");
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("p2-extraction: {e}");
            ExitCode::FAILURE
        }
    }
}
