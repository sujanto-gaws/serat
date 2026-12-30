//! What `ix_links_tag` costs a save: paired saves through the real writer, into one
//! index with it and one without (task #343; NFR-PRF-03, NFR-PRF-05; ADR-0022
//! Amendment 5, ADR-0019). Reports, does not gate.
//!
//! Both indexes are one rebuild of the 20k vault, copied, with the index dropped from
//! the copy. The notes saved are three added ones with 10, 50 and 200 inline tags, the
//! highest in-degree note and `notes/Deprecating credential 2.md`. Each save of one is
//! made into both indexes, in alternating order, and timed from the file read to
//! `flush()` returning. The WAL is truncated before each, so the frames the WAL hook
//! reports are that save's alone. No checkpointer runs. Tag names are long, the dearer
//! case.
//!
//! The note with 200 tags is saved in three sittings and judged by Amendment 5's "Before
//! merge" item 4: the median rise is at most 10 frames, every sitting's p95 with the index
//! is at or below 50 ms, and the median of the sitting medians with it is at most 5 ms
//! above that without. A `MISS` is printed and does not change the exit status; a run
//! that stops short says it did not complete.
//!
//! ```text
//! cargo run --release -p budget --bin p2-tag-save
//! ```

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

use budget::{Samples, ensure_vault};
use rusqlite::Connection;
use rusqlite::hooks::Wal;
use serat_core::{IndexOp, IndexWriter as _, NoteParser as _, NoteSource as _, VaultPath};
use serat_index::{ActorOptions, IndexActor, index_path, rebuild};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

const WARMUPS: usize = 5;
/// Paired saves of a note in one sitting.
const SAVES: usize = 150;
const SITTINGS: usize = 3;
const TAGGED: [usize; 3] = [10, 50, 200];
/// Amendment 5's limits on the note with the most tags.
const RISE_FRAMES: i64 = 10;
const P95_MS: f64 = 50.0;
const MEDIAN_RISE_MS: f64 = 5.0;
const MANY_FIELDS: &str = "notes/Deprecating credential 2.md";

/// The frames in the WAL after the last commit.
static FRAMES: AtomicI32 = AtomicI32::new(0);

// The WAL observer's signature.
#[allow(clippy::unnecessary_wraps)]
fn on_wal(_: &mut Wal, frames: i32) -> rusqlite::Result<()> {
    FRAMES.store(frames, Ordering::SeqCst);
    Ok(())
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// One of the two indexes and its writer.
struct Arm {
    actor: IndexActor,
    /// Truncates the WAL between saves.
    side: Connection,
}

impl Arm {
    fn open(dir: &Path, tag_index: bool) -> Result<Self, String> {
        let db = index_path(dir);
        let side = Connection::open(&db).map_err(text)?;
        if !tag_index {
            side.execute_batch("DROP INDEX ix_links_tag")
                .map_err(text)?;
        }
        let found: i64 = side
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'ix_links_tag'",
                [],
                |r| r.get(0),
            )
            .map_err(text)?;
        if (found == 1) != tag_index {
            return Err(format!(
                "{}: ix_links_tag found {found} times",
                db.display()
            ));
        }
        let actor = IndexActor::with_options(
            serat_index::open(&db).map_err(text)?,
            ActorOptions {
                checkpointer: false,
                wal_observer: Some(on_wal),
                ..ActorOptions::default()
            },
        );
        Ok(Self { actor, side })
    }

    /// One save: its time in milliseconds and the frames it wrote.
    fn save(&self, source: &Vault, path: &VaultPath) -> Result<(std::time::Duration, i32), String> {
        let busy: i64 = self
            .side
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(text)?;
        if busy != 0 {
            return Err("the WAL could not be truncated".to_owned());
        }
        FRAMES.store(0, Ordering::SeqCst);
        let writer = self.actor.handle();
        let started = Instant::now();
        let loaded = source.load(path).map_err(text)?;
        let parsed = CommonMarkParser.parse(path, &loaded.bytes).map_err(text)?;
        writer
            .submit(IndexOp::UpsertNote {
                meta: loaded.meta,
                parsed: Box::new(parsed),
            })
            .map_err(text)?;
        writer.flush().map_err(text)?;
        let took = started.elapsed();
        match FRAMES.load(Ordering::SeqCst) {
            0 => Err(format!("{}: the save wrote no frame", path.as_str())),
            frames => Ok((took, frames)),
        }
    }
}

/// Median, lowest and highest.
fn spread(mut of: Vec<i64>) -> (i64, i64, i64) {
    of.sort_unstable();
    (of[of.len() / 2], of[0], of[of.len() - 1])
}

/// One sitting of paired saves of one note: without the index, then with it.
struct Sitting {
    p50: [f64; 2],
    p95: [f64; 2],
    frames: [Vec<i64>; 2],
}

impl Sitting {
    /// The frames each save wrote with the index, over the same save without.
    fn rises(&self) -> Vec<i64> {
        self.frames[1]
            .iter()
            .zip(&self.frames[0])
            .map(|(with, without)| with - without)
            .collect()
    }
}

/// `first` turns the order in which the two indexes lead, from one sitting to the next.
fn sit(source: &Vault, note: &str, arms: &[Arm; 2], first: usize) -> Result<Sitting, String> {
    let path = VaultPath::new(note).map_err(text)?;
    let mut times = [Samples::new(), Samples::new()];
    let mut frames = [Vec::new(), Vec::new()];
    for i in 0..WARMUPS + SAVES {
        let lead = (first + i) % 2;
        for arm in [lead, 1 - lead] {
            let (took, wrote) = arms[arm].save(source, &path)?;
            if i >= WARMUPS {
                times[arm].push(took);
                frames[arm].push(i64::from(wrote));
            }
        }
    }
    Ok(Sitting {
        p50: [times[0].percentile(0.5), times[1].percentile(0.5)],
        p95: [times[0].percentile(0.95), times[1].percentile(0.95)],
        frames,
    })
}

fn report(label: &str, sitting: &Sitting, frame_bytes: i64) {
    let mut line = label.to_owned();
    for (arm, name) in ["without", "with"].iter().enumerate() {
        let (median, low, high) = spread(sitting.frames[arm].clone());
        let _ = write!(
            line,
            "\n  {name:8} frames median {median:5} (min {low}, max {high})  bytes median {:9}  \
             p50 {:7.2} ms  p95 {:7.2} ms",
            median * frame_bytes,
            sitting.p50[arm],
            sitting.p95[arm],
        );
    }
    let rise = spread(sitting.rises());
    println!(
        "{line}\n  paired rise: frames median {:+} (min {:+}, max {:+}), bytes median {:+}",
        rise.0,
        rise.1,
        rise.2,
        rise.0 * frame_bytes,
    );
}

fn verdict(passed: bool) -> &'static str {
    if passed { "PASS" } else { "MISS" }
}

/// Amendment 5, "Before merge" item 4.
fn judge(note: &str, sittings: &[Sitting]) {
    let (rise, _, largest) = spread(sittings.iter().flat_map(Sitting::rises).collect());
    let worst = sittings.iter().map(|s| s.p95[1]).fold(0.0, f64::max);
    let median = |arm: usize| {
        let mut of: Vec<f64> = sittings.iter().map(|s| s.p50[arm]).collect();
        of.sort_by(f64::total_cmp);
        of[of.len() / 2]
    };
    let slower = median(1) - median(0);
    let p95s: Vec<String> = sittings
        .iter()
        .map(|s| format!("{:.2}", s.p95[1]))
        .collect();
    println!("condition 4, {note}, {} sittings:", sittings.len());
    println!(
        "  {}  median rise {rise:+} WAL frames (limit {RISE_FRAMES}; largest single save {largest:+})",
        verdict(rise <= RISE_FRAMES)
    );
    println!(
        "  {}  p95 with the index, by sitting: {} ms (limit {P95_MS} ms each)",
        verdict(worst <= P95_MS),
        p95s.join(", ")
    );
    println!(
        "  {}  median of the sitting medians: {:.2} ms with, {:.2} ms without, {slower:+.2} ms \
         (limit +{MEDIAN_RISE_MS} ms)",
        verdict(slower <= MEDIAN_RISE_MS),
        median(1),
        median(0),
    );
}

/// The three added notes, in a vault of their own.
fn tagged_notes(dir: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(text)?;
    TAGGED
        .iter()
        .map(|&n| {
            let name = format!("tags-{n}.md");
            let body: String = (0..n)
                .map(|i| {
                    let area = i * 37 % 997;
                    format!(
                        "Line {i} is about #area-{area:03}/long-running-project/follow-up-{i}\n\n"
                    )
                })
                .collect();
            std::fs::write(dir.join(&name), body).map_err(text)?;
            Ok(name)
        })
        .collect()
}

fn measure_all(work: &Path) -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let real = Vault::open(&vault.path).map_err(text)?;
    let dirs: [PathBuf; 2] = [work.join("without"), work.join("with")];
    rebuild(&real, &CommonMarkParser, &vault.path, &dirs[1]).map_err(text)?;
    let copy = index_path(&dirs[0]);
    std::fs::create_dir_all(copy.parent().ok_or("an index path without a parent")?)
        .map_err(text)?;
    std::fs::copy(index_path(&dirs[1]), &copy).map_err(text)?;
    let arms = [Arm::open(&dirs[0], false)?, Arm::open(&dirs[1], true)?];

    let hub: String = arms[1]
        .side
        .query_row(
            "SELECT p.path FROM links l JOIN notes p ON p.id = l.dst_note
              WHERE l.kind IN ('wiki','embed','md')
              GROUP BY l.dst_note ORDER BY count(*) DESC, p.path LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(text)?;
    let page: i64 = arms[1]
        .side
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(text)?;
    // A WAL frame is a 24-byte header and a page.
    let frame_bytes = page + 24;
    println!("{SAVES} paired saves a sitting after {WARMUPS} warm-ups, {page}-byte pages");

    let added_dir = work.join("added");
    let added = tagged_notes(&added_dir)?;
    let added_vault = Vault::open(&added_dir).map_err(text)?;
    for (note, n) in added.iter().zip(TAGGED) {
        let count = if n == TAGGED[2] { SITTINGS } else { 1 };
        let mut sittings = Vec::new();
        for i in 0..count {
            let sitting = sit(&added_vault, note, &arms, i)?;
            report(&format!("{note}, sitting {}", i + 1), &sitting, frame_bytes);
            sittings.push(sitting);
        }
        if count == SITTINGS {
            judge(note, &sittings);
        }
        let tags: i64 = arms[1]
            .side
            .query_row(
                "SELECT count(*) FROM links l JOIN notes p ON p.id = l.src_note
                  WHERE p.path = ?1 AND l.kind = 'tag'",
                [note],
                |r| r.get(0),
            )
            .map_err(text)?;
        if usize::try_from(tags) != Ok(n) {
            return Err(format!("{note} has {tags} tag rows, expected {n}"));
        }
    }
    for note in [hub.as_str(), MANY_FIELDS] {
        report(note, &sit(&real, note, &arms, 0)?, frame_bytes);
    }
    Ok(())
}

fn run() -> Result<(), String> {
    println!(
        "p2-tag-save: started; a log without `completed` below never completed, and is no pass"
    );
    let work = std::env::temp_dir().join(format!("p2-tag-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let measured = measure_all(&work);
    let _ = std::fs::remove_dir_all(&work);
    measured
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => {
            println!("p2-tag-save: completed");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("p2-tag-save: DID NOT COMPLETE, which is no pass: {error}");
            ExitCode::FAILURE
        }
    }
}
