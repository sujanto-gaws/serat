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
//! So each timed save starts a new WAL, and SQLite syncs a new WAL's header even at
//! `synchronous = NORMAL`: every `index` time here holds a sync that a product save pays
//! only after a checkpoint. The truncating connection syncs, as SQLite does by default, so
//! that nothing is left unwritten when a save's clock starts. That costs most of the run on
//! windows-latest, and turning it off is not harmless. With it at `synchronous = OFF` (run
//! 52833725742) the highest in-degree note's median save with the index read 532 ms, against
//! 27 and 33 ms in runs that synced (52826174913, 52826203772): the timed saves paid for
//! pages the truncates had left unwritten. That cause is inferred from those runs, not
//! traced.
//!
//! A further set of three sittings of the 200-tag note truncates once, before each sitting,
//! and not before a save, so its saves after the first append to a WAL as most product saves
//! do and hold no header sync. It shows what that sync and the truncate before it add to the
//! sittings above. It is judged by nothing and is not Amendment 5's condition. No checkpoint
//! runs within a sitting, so its WAL grows longer than the product lets it.
//!
//! The first sitting of a note differs from the later ones in the writer's own work: that
//! of the 200-tag note holds a few saves of many times the median frames, merges of the
//! full-text index, and the later sittings hold none. Each sitting's line counts them.
//! They do not explain a `MISS`. There are about six in each arm, too few to put the p95
//! over 50 ms by themselves: the p95 of 150 saves is the eighth slowest, and a run on the same
//! code that passed (p95 24.32 ms) had them too. But they take most of the seven slow saves
//! that such a p95 leaves room for, so a slow machine tips it over. In run 52847591229 the
//! first sitting had 8 saves over 50 ms in each arm, 5 of them merges (460 to 937 frames),
//! and its p95 was 52.16 ms with the index and 52.48 without. The merges are the writer's
//! work in the product as well, so they concern NFR-PRF-03 and not the tag index.
//!
//! Every measured save over 50 ms, in either arm, is printed with where it stood and where
//! its time went. This bin submits to the writer and writes no file, so it has none of
//! `prf03-save-to-index`'s `write`, `sync` and `rename`; its `load`, `parse` and `submit`
//! are the same steps, and `index` is `flush()`, split at the WAL hook.
//!
//! The note with 200 tags is saved in three sittings and judged by Amendment 5's "Before
//! merge" item 4: the median rise is at most 10 frames, every sitting's p95 with the index
//! is at or below 50 ms, and the median of the sitting medians with it is at most 5 ms
//! above that without. A `MISS` is printed and does not change the exit status; a run
//! that stops short says it did not complete.
//!
//! Item 4 is judged from a tag index that holds no tag but those of the added notes: the
//! 20k vault has none in a body. A save into a filled one can cost more. With 36,727 tags
//! already present the review of task #343 read rises of +1, +5 and +6 frames for the
//! notes with 10, 50 and 200 tags. A second report, judged by nothing, starts from the
//! tagged variant of the vault ([`budget::tag_overlay`]) and saves the added notes again.
//!
//! ```text
//! cargo run --release -p budget --bin p2-tag-save
//! ```

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use budget::{Samples, ensure_vault, tag_overlay};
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

/// The frames in the WAL after the last commit, and when the hook said so.
static FRAMES: AtomicI32 = AtomicI32::new(0);
static COMMITTED: Mutex<Option<Instant>> = Mutex::new(None);
/// Saves made so far, both arms and warm-ups included.
static SAVED: AtomicUsize = AtomicUsize::new(0);

// The WAL observer's signature.
#[allow(clippy::unnecessary_wraps)]
fn on_wal(_: &mut Wal, frames: i32) -> rusqlite::Result<()> {
    FRAMES.store(frames, Ordering::SeqCst);
    *COMMITTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    Ok(())
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// One save: what it wrote and where its time went.
struct Save {
    frames: i32,
    /// From the file read to `flush()` returning.
    total: Duration,
    load: Duration,
    parse: Duration,
    submit: Duration,
    /// `flush()`, and the part of it after the WAL hook was entered.
    index: Duration,
    after_commit: Duration,
    /// The truncate before the save, which is not timed with it.
    truncate: Duration,
    /// Its place among all the saves of the run.
    ordinal: usize,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// What happens to the WAL before a save.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Truncated before every save: what condition 4 is judged on.
    Truncated,
    /// Truncated before the sitting only.
    Appending,
}

/// One of the two indexes and its writer.
struct Arm {
    actor: IndexActor,
    /// Truncates the WAL between saves.
    side: Connection,
    /// The frames in the WAL after this arm's last save; 0 once truncated.
    wal_end: AtomicI32,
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
        Ok(Self {
            actor,
            side,
            wal_end: AtomicI32::new(0),
        })
    }

    /// Checkpoint the whole WAL and empty it.
    fn truncate(&self) -> Result<(), String> {
        let busy: i64 = self
            .side
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(text)?;
        if busy != 0 {
            return Err("the WAL could not be truncated".to_owned());
        }
        self.wal_end.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn save(&self, source: &Vault, path: &VaultPath, mode: Mode) -> Result<Save, String> {
        let before = Instant::now();
        if mode == Mode::Truncated {
            self.truncate()?;
        }
        let truncate = before.elapsed();
        FRAMES.store(0, Ordering::SeqCst);
        let writer = self.actor.handle();
        let started = Instant::now();
        let loaded = source.load(path).map_err(text)?;
        let read = Instant::now();
        let parsed = CommonMarkParser.parse(path, &loaded.bytes).map_err(text)?;
        let parsed_at = Instant::now();
        writer
            .submit(IndexOp::UpsertNote {
                meta: loaded.meta,
                parsed: Box::new(parsed),
                unread: None,
            })
            .map_err(text)?;
        let submitted = Instant::now();
        writer.flush().map_err(text)?;
        let done = Instant::now();
        let committed = COMMITTED.lock().unwrap_or_else(|e| e.into_inner()).take();
        let end = FRAMES.load(Ordering::SeqCst);
        let frames = end - self.wal_end.swap(end, Ordering::SeqCst);
        let (Some(committed), true) = (committed, frames > 0) else {
            return Err(format!("{}: the save wrote no frame", path.as_str()));
        };
        Ok(Save {
            frames,
            total: done - started,
            load: read - started,
            parse: parsed_at - read,
            submit: submitted - parsed_at,
            index: done - submitted,
            after_commit: done.saturating_duration_since(committed),
            truncate,
            ordinal: SAVED.fetch_add(1, Ordering::Relaxed) + 1,
        })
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
    /// A line for each measured save over [`P95_MS`].
    slow: Vec<String>,
    /// The whole sitting and the truncates in it, warm-ups included.
    took: Duration,
    truncating: Duration,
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
fn sit(
    source: &Vault,
    note: &str,
    arms: &[Arm; 2],
    first: usize,
    mode: Mode,
) -> Result<Sitting, String> {
    let path = VaultPath::new(note).map_err(text)?;
    let mut times = [Samples::new(), Samples::new()];
    let mut frames = [Vec::new(), Vec::new()];
    let mut slow = Vec::new();
    let mut truncating = Duration::ZERO;
    if mode == Mode::Appending {
        for arm in arms {
            arm.truncate()?;
        }
    }
    let started = Instant::now();
    for i in 0..WARMUPS + SAVES {
        let lead = (first + i) % 2;
        for arm in [lead, 1 - lead] {
            let save = arms[arm].save(source, &path, mode)?;
            truncating += save.truncate;
            if i < WARMUPS {
                continue;
            }
            times[arm].push(save.total);
            frames[arm].push(i64::from(save.frames));
            if ms(save.total) > P95_MS {
                slow.push(format!(
                    "    over {P95_MS} ms: {} {}, save {} of {SAVES} ({}), run save {}, \
                     {} frames: total {:.1} = load {:.1}, parse {:.1}, submit {:.1}, index {:.1} \
                     (to the WAL hook {:.1}, after it {:.1}); truncate before it {:.1} ms",
                    ["without", "with"][arm],
                    note,
                    i - WARMUPS + 1,
                    if arm == lead {
                        "first of the pair"
                    } else {
                        "second of the pair"
                    },
                    save.ordinal,
                    save.frames,
                    ms(save.total),
                    ms(save.load),
                    ms(save.parse),
                    ms(save.submit),
                    ms(save.index),
                    ms(save.index.saturating_sub(save.after_commit)),
                    ms(save.after_commit),
                    ms(save.truncate),
                ));
            }
        }
    }
    Ok(Sitting {
        p50: [times[0].percentile(0.5), times[1].percentile(0.5)],
        p95: [times[0].percentile(0.95), times[1].percentile(0.95)],
        frames,
        slow,
        took: started.elapsed(),
        truncating,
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
    // A save far over the median wrote a merge of the full-text index or the like.
    let big: Vec<usize> = sitting
        .frames
        .iter()
        .map(|of| {
            let twice = 2 * spread(of.clone()).0;
            of.iter().filter(|&&f| f > twice).count()
        })
        .collect();
    println!(
        "  sitting took {:.1} s, of it {:.1} s truncating; saves over {P95_MS} ms: {}; saves of \
         more than twice the median frames: {} without, {} with",
        sitting.took.as_secs_f64(),
        sitting.truncating.as_secs_f64(),
        sitting.slow.len(),
        big[0],
        big[1]
    );
    for line in &sitting.slow {
        println!("{line} [{}]", label.lines().next().unwrap_or(label));
    }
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

/// Two indexes of one build, the first with `ix_links_tag` dropped.
fn paired(
    work: &Path,
    build: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<[Arm; 2], String> {
    // The index makes its own folder and nothing above it (#443).
    std::fs::create_dir_all(work).map_err(text)?;
    let dirs: [PathBuf; 2] = [work.join("without"), work.join("with")];
    build(&dirs[1])?;
    let copy = index_path(&dirs[0]);
    std::fs::create_dir_all(copy.parent().ok_or("an index path without a parent")?)
        .map_err(text)?;
    std::fs::copy(index_path(&dirs[1]), &copy).map_err(text)?;
    Ok([Arm::open(&dirs[0], false)?, Arm::open(&dirs[1], true)?])
}

/// The note's `n` tags are rows of the index.
fn check_tags(arms: &[Arm; 2], note: &str, n: usize) -> Result<(), String> {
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
    Ok(())
}

fn measure_all(work: &Path) -> Result<(), String> {
    let vault = ensure_vault("20k")?;
    let real = Vault::open(&vault.path).map_err(text)?;
    let arms = paired(&work.join("empty"), |dir| {
        rebuild(&real, &CommonMarkParser, &vault.path, dir)
            .map(drop)
            .map_err(text)
    })?;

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
            let sitting = sit(&added_vault, note, &arms, i, Mode::Truncated)?;
            report(&format!("{note}, sitting {}", i + 1), &sitting, frame_bytes);
            sittings.push(sitting);
        }
        // Before any verdict: a note whose tags were not indexed measures nothing.
        check_tags(&arms, note, n)?;
        if count == SITTINGS {
            judge(note, &sittings);
        }
    }
    for note in [hub.as_str(), MANY_FIELDS] {
        let sitting = sit(&real, note, &arms, 0, Mode::Truncated)?;
        report(note, &sitting, frame_bytes);
    }
    // Last on these indexes, so that what is above runs as if this were not here.
    println!("UNJUDGED, not condition 4: no truncate before a save (one before each sitting):");
    let note = &added[TAGGED.len() - 1];
    for i in 0..SITTINGS {
        let sitting = sit(&added_vault, note, &arms, i, Mode::Appending)?;
        let label = format!("UNJUDGED no truncate, {note}, sitting {}", i + 1);
        report(&label, &sitting, frame_bytes);
    }
    drop(arms);

    let arms = paired(&work.join("filled"), |dir| {
        tag_overlay::rebuild_20k(&vault.path, dir)
    })?;
    let present: i64 = arms[1]
        .side
        .query_row("SELECT count(*) FROM links WHERE kind = 'tag'", [], |r| {
            r.get(0)
        })
        .map_err(text)?;
    println!("second start, {present} tags already present (reported, not judged):");
    for (note, n) in added.iter().zip(TAGGED) {
        let sitting = sit(&added_vault, note, &arms, 0, Mode::Truncated)?;
        report(note, &sitting, frame_bytes);
        check_tags(&arms, note, n)?;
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
