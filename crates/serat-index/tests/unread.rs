//! The notes Serat could not read (#402, #404; US-05, FR-NAV-01, FR-VLT-01, C-02): each
//! is listed by name with its reason, on every path that indexes, and the index always
//! equals what a rebuild would produce from the disk now.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serat_core::{
    ContentHash, IndexWriter as _, LoadedNote, NoteKind, NoteMeta, NoteParser, NoteSource,
    ParseError, ParsedNote, SourceEntry, UnreadReason, VaultError, VaultPath,
};
use serat_index::external::{CatchUp, Outcome, Reconciler};
use serat_index::switcher::Corpus;
use serat_index::{IndexHandle, Reader, rebuild, schema};

mod support;

use support::{LineParser, SpyEcho};

/// Older than any catch-up window, so only the stat or the row makes a file a candidate.
const OLD: i64 = 1_000;

#[derive(Default)]
struct State {
    files: BTreeMap<String, (Vec<u8>, i64)>,
    /// Listed by a walk, and every read refused.
    refused: BTreeSet<String>,
    /// Online only.
    away: BTreeSet<String>,
    /// The vault is closing: every read is stopped.
    stopped: bool,
}

#[derive(Default)]
struct Disk(Mutex<State>);

fn path(raw: &str) -> VaultPath {
    VaultPath::new(raw).expect("path")
}

fn kind_of(path: &VaultPath) -> NoteKind {
    if path.is_markdown() {
        NoteKind::Note
    } else {
        NoteKind::Asset
    }
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(since.as_millis()).expect("millis")
}

impl Disk {
    fn write_at(&self, at: &str, body: &[u8], mtime_ms: i64) {
        let mut state = self.0.lock().unwrap();
        state.files.insert(at.to_owned(), (body.to_vec(), mtime_ms));
    }

    fn write(&self, at: &str, body: &[u8]) {
        self.write_at(at, body, OLD);
    }

    fn refuse(&self, at: &str) {
        self.0.lock().unwrap().refused.insert(at.to_owned());
    }

    fn allow(&self, at: &str) {
        self.0.lock().unwrap().refused.remove(at);
    }

    fn free(&self, at: &str) {
        self.0.lock().unwrap().away.insert(at.to_owned());
    }

    fn stop(&self) {
        self.0.lock().unwrap().stopped = true;
    }

    fn download(&self, at: &str) {
        self.0.lock().unwrap().away.remove(at);
    }
}

impl NoteSource for Disk {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        let state = self.0.lock().unwrap();
        Ok(state
            .files
            .iter()
            .map(|(at, (bytes, mtime_ms))| SourceEntry {
                path: path(at),
                kind: kind_of(&path(at)),
                size: bytes.len() as u64,
                mtime_ms: *mtime_ms,
                local: state.away.contains(at).then_some(false),
            })
            .collect())
    }

    fn load(&self, at: &VaultPath) -> Result<LoadedNote, VaultError> {
        let state = self.0.lock().unwrap();
        let (bytes, mtime_ms) =
            state
                .files
                .get(at.as_str())
                .cloned()
                .ok_or_else(|| VaultError::NotFound {
                    path: at.to_string(),
                })?;
        if state.away.contains(at.as_str()) {
            return Err(VaultError::NotLocal {
                path: at.to_string(),
                note_kind: kind_of(at),
                size: bytes.len() as u64,
                mtime_ms,
            });
        }
        if state.stopped {
            return Err(VaultError::Stopped {
                path: at.to_string(),
            });
        }
        if state.refused.contains(at.as_str()) {
            return Err(VaultError::Io {
                path: at.to_string(),
                message: "permission denied".to_owned(),
            });
        }
        let mut digest = [0u8; 32];
        for (i, byte) in bytes.iter().enumerate() {
            digest[i % 32] = digest[i % 32].wrapping_mul(31).wrapping_add(*byte);
        }
        Ok(LoadedNote {
            meta: NoteMeta {
                path: at.clone(),
                kind: kind_of(at),
                hash: ContentHash::from_bytes(digest),
                size: bytes.len() as u64,
                mtime_ms,
            },
            bytes,
        })
    }
}

/// `LineParser`, which refuses bytes that are not UTF-8 and panics on `PANIC`.
#[derive(Default)]
struct Strict(LineParser);

impl NoteParser for Strict {
    fn parse(&self, at: &VaultPath, bytes: &[u8]) -> Result<ParsedNote, ParseError> {
        if std::str::from_utf8(bytes).is_err() {
            return Err(ParseError::NotUtf8 {
                path: at.to_string(),
                offset: 0,
            });
        }
        assert!(
            !bytes.windows(5).any(|window| window == b"PANIC"),
            "the parser fails on this note"
        );
        self.0.parse(at, bytes)
    }
}

const NOT_UTF8: &[u8] = b"# caf\xe9\n";

/// One note of each reason, and two that are read.
fn disk() -> Disk {
    let disk = Disk::default();
    disk.write("good.md", b"# Good\n");
    disk.write("empty.md", b"");
    disk.write("bytes.md", NOT_UTF8);
    disk.write("d/panic.md", b"PANIC\n");
    disk.write("d/locked.md", b"# Locked\n");
    disk.write("d/locked.pdf", b"%PDF");
    disk.refuse("d/locked.md");
    disk.refuse("d/locked.pdf");
    disk
}

const EXPECTED: [(&str, UnreadReason); 3] = [
    ("bytes.md", UnreadReason::NotUtf8),
    ("d/locked.md", UnreadReason::NotReadable),
    ("d/panic.md", UnreadReason::ParserFailed),
];

/// Every row, in every column but the ids, and the blocks.
fn dump(index: &std::path::Path) -> Vec<String> {
    let conn = schema::open(&serat_index::index_path(index)).expect("open");
    let mut out = Vec::new();
    for sql in [
        "SELECT quote(path), quote(title), quote(type), quote(kind), quote(mtime), quote(size),
                quote(hash), quote(local), quote(word_count), quote(unread_reason)
           FROM notes ORDER BY path",
        "SELECT quote(n.path), quote(b.ord), quote(b.text)
           FROM blocks b JOIN notes n ON n.id = b.note_id ORDER BY n.path, b.ord",
    ] {
        let mut statement = conn.prepare(sql).expect("prepare");
        let columns = statement.column_count();
        let rows = statement
            .query_map([], |row| {
                (0..columns)
                    .map(|i| row.get::<_, String>(i))
                    .collect::<Result<Vec<_>, _>>()
            })
            .expect("query");
        out.extend(rows.map(|row| row.expect("row").join("|")));
    }
    out
}

fn rebuilt(disk: &Disk) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let index = dir.path().join(".serat");
    rebuild(disk, &Strict::default(), dir.path(), &index).expect("rebuild");
    dump(&index)
}

struct Open {
    _dir: tempfile::TempDir,
    index: std::path::PathBuf,
    handle: IndexHandle,
    parser: Strict,
}

fn built(disk: &Disk) -> Open {
    let dir = tempfile::tempdir().expect("temp dir");
    let index = dir.path().join(".serat");
    let parser = Strict::default();
    rebuild(disk, &parser, dir.path(), &index).expect("rebuild");
    Open {
        handle: IndexHandle::open(&index).expect("open"),
        _dir: dir,
        index,
        parser,
    }
}

impl Open {
    fn catch_up(&self, disk: &Disk) -> Outcome {
        let entries = disk.entries().expect("walk");
        let started = now_ms();
        let outcome = Reconciler::new(&self.handle)
            .catch_up(
                disk,
                &self.parser,
                &entries,
                CatchUp::PathsAndMtime,
                Some(started),
            )
            .expect("catch-up");
        self.handle.writer().flush().expect("flush");
        outcome
    }

    fn watcher(&self, disk: &Disk, paths: &[&str]) -> Outcome {
        let paths: Vec<VaultPath> = paths.iter().map(|p| path(p)).collect();
        let outcome = Reconciler::new(&self.handle)
            .index_paths(disk, &self.parser, &|_, _| false, &paths)
            .expect("round");
        self.handle.writer().flush().expect("flush");
        outcome
    }

    fn save(&self, disk: &Disk, at: &str) {
        self.handle
            .apply(disk, &self.parser, &SpyEcho::default(), &path(at))
            .expect("apply");
        self.handle.writer().flush().expect("flush");
    }

    fn reader(&self) -> Reader {
        Reader::open(&serat_index::index_path(&self.index)).expect("reader")
    }

    fn unread(&self) -> Vec<(String, UnreadReason)> {
        let page = self.reader().unread_notes_page(0, 500).expect("page");
        assert_eq!(page.total as usize, page.notes.len());
        page.notes
            .into_iter()
            .map(|note| (note.path, note.reason))
            .collect()
    }

    fn has(&self, at: &str) -> bool {
        dump(&self.index)
            .iter()
            .any(|row| row.starts_with(&format!("'{at}'|")))
    }
}

fn expected(rows: &[(&str, UnreadReason)]) -> Vec<(String, UnreadReason)> {
    rows.iter()
        .map(|(at, reason)| ((*at).to_owned(), *reason))
        .collect()
}

#[test]
fn a_rebuild_lists_each_reason_and_gives_an_unreadable_note_a_row_by_name() {
    let disk = disk();
    let open = built(&disk);
    assert_eq!(open.unread(), expected(&EXPECTED));
    let locked = dump(&open.index)
        .into_iter()
        .find(|row| row.starts_with("'d/locked.md'|"))
        .expect("row");
    // The whole row, written out: comparing with a rebuild cannot see it change. The
    // golden hash has no such row either, so a change here needs a new INDEX_VERSION.
    assert_eq!(
        locked, "'d/locked.md'|'locked'|NULL|'note'|1000|9|''|1|0|'not_readable'",
        "a change to a not_readable row needs a new INDEX_VERSION"
    );
    assert!(!open.has("d/locked.pdf"), "a binary gets no row");
    let other = tempfile::tempdir().expect("temp dir");
    let report = rebuild(&disk, &Strict::default(), other.path(), other.path()).expect("rebuild");
    assert_eq!(report.skipped, 1, "only the binary is left out");
    // The empty note and the good one are read: no reason.
    assert!(open.has("empty.md"));
    let reader = open.reader();
    assert!(reader.note_check("good.md").expect("check").is_some());
    assert!(reader.note_check("d/locked.md").expect("check").is_none());
    let corpus = Corpus::from_index(&serat_index::index_path(&open.index)).expect("corpus");
    assert_eq!(corpus.unread_notes(), 3);
    assert_eq!(corpus.not_readable(), ["d/locked.md"]);
    assert!(corpus.not_local().is_empty());
}

#[test]
fn the_count_covers_every_page() {
    let disk = disk();
    let open = built(&disk);
    let reader = open.reader();
    for (offset, want) in [(0, &EXPECTED[..2]), (2, &EXPECTED[2..]), (3, &[][..])] {
        let page = reader.unread_notes_page(offset, 2).expect("page");
        assert_eq!(page.total, 3);
        let got: Vec<_> = page.notes.into_iter().map(|n| (n.path, n.reason)).collect();
        assert_eq!(got, expected(want), "from {offset}");
    }
}

#[test]
fn a_note_loses_its_reason_when_it_is_read_and_gains_one_when_it_stops_being() {
    for by_save in [false, true] {
        let disk = disk();
        let open = built(&disk);
        let touch = |paths: &[&str]| {
            if by_save {
                for at in paths {
                    open.save(&disk, at);
                }
            } else {
                open.watcher(&disk, paths);
            }
        };
        // Fixed.
        disk.write("bytes.md", b"# Cafe\n");
        disk.write("d/panic.md", b"calm\n");
        disk.allow("d/locked.md");
        touch(&["bytes.md", "d/panic.md", "d/locked.md"]);
        assert_eq!(open.unread(), [], "by_save {by_save}");
        assert_eq!(dump(&open.index), rebuilt(&disk));
        // Broken later.
        disk.write("good.md", NOT_UTF8);
        disk.write("empty.md", b"PANIC\n");
        touch(&["good.md", "empty.md"]);
        assert_eq!(
            open.unread(),
            expected(&[
                ("empty.md", UnreadReason::ParserFailed),
                ("good.md", UnreadReason::NotUtf8),
            ])
        );
        assert_eq!(dump(&open.index), rebuilt(&disk));
    }
}

#[test]
fn an_unreadable_note_is_tried_by_every_comparison_and_written_once() {
    let disk = disk();
    let open = built(&disk);
    let again = open.catch_up(&disk);
    assert_eq!(again.upserted, 0, "the row already says so: {again:?}");
    assert_eq!(again.unreadable, 2);
    assert_eq!(open.watcher(&disk, &["d/locked.md"]).upserted, 0);
    // Changed while still refused, the size alone and then the time alone: the row
    // says what a rebuild would.
    for (body, mtime_ms) in [
        (&b"# Locked, longer\n"[..], OLD),
        (b"# Locked, longer\n", OLD + 1),
    ] {
        disk.write_at("d/locked.md", body, mtime_ms);
        assert_eq!(open.catch_up(&disk).upserted, 1);
        assert_eq!(dump(&open.index), rebuilt(&disk));
        assert_eq!(open.catch_up(&disk).upserted, 0);
    }
    // Readable again, with the size and time it always had.
    disk.allow("d/locked.md");
    open.catch_up(&disk);
    assert_eq!(open.unread(), expected(&[EXPECTED[0], EXPECTED[2]]));
    assert!(
        open.reader()
            .note_check("d/locked.md")
            .expect("check")
            .is_some()
    );
}

#[test]
fn a_catch_up_and_a_folder_walk_give_the_row_and_a_watcher_path_does_not() {
    let disk = disk();
    let open = built(&disk);
    for at in ["d/seen.md", "d/folder.md"] {
        disk.write(at, b"# New\n");
        disk.refuse(at);
    }
    open.watcher(&disk, &["d/seen.md", "d/folder.md"]);
    open.save(&disk, "d/seen.md");
    assert!(!open.has("d/seen.md") && !open.has("d/folder.md"));

    let entries: Vec<SourceEntry> = disk
        .entries()
        .expect("walk")
        .into_iter()
        .filter(|entry| entry.path.as_str().starts_with("d/"))
        .collect();
    Reconciler::new(&open.handle)
        .reconcile_dir(&disk, &open.parser, &path("d"), &entries)
        .expect("folder");
    open.handle.writer().flush().expect("flush");
    assert!(open.has("d/seen.md") && open.has("d/folder.md"));

    disk.write("late.md", b"# Late\n");
    disk.refuse("late.md");
    assert_eq!(open.catch_up(&disk).upserted, 1);
    assert_eq!(dump(&open.index), rebuilt(&disk));
}

#[test]
fn a_note_that_was_read_keeps_its_text_when_the_disk_refuses_it() {
    let disk = disk();
    let open = built(&disk);
    let before = dump(&open.index);
    disk.refuse("good.md");
    disk.write("good.md", b"# Good, edited\n");
    open.watcher(&disk, &["good.md"]);
    open.catch_up(&disk);
    assert_eq!(dump(&open.index), before);
}

#[test]
fn online_only_and_unreadable_are_never_both() {
    for by_watcher in [false, true] {
        let disk = disk();
        disk.free("good.md");
        let open = built(&disk);
        assert_eq!(open.unread(), expected(&EXPECTED));
        // Here now, and refused.
        disk.download("good.md");
        disk.refuse("good.md");
        if by_watcher {
            open.watcher(&disk, &["good.md"]);
        } else {
            open.catch_up(&disk);
        }
        assert_eq!(open.unread().len(), 4, "by_watcher {by_watcher}");
        assert_eq!(dump(&open.index), rebuilt(&disk));
        let db = serat_index::index_path(&open.index);
        assert!(
            Corpus::from_index(&db)
                .expect("corpus")
                .not_local()
                .is_empty()
        );
        // Online only again: no reason.
        disk.free("good.md");
        open.watcher(&disk, &["good.md"]);
        assert_eq!(open.unread(), expected(&EXPECTED));
        assert_eq!(dump(&open.index), rebuilt(&disk));
    }
}

#[test]
fn a_refused_binary_loses_its_online_only_row_in_a_comparison_only() {
    let disk = disk();
    disk.write("x.pdf", b"%PDF");
    disk.free("x.pdf");
    let open = built(&disk);
    let online_only = || {
        let db = serat_index::index_path(&open.index);
        Corpus::from_index(&db).expect("corpus").not_local().len()
    };
    assert!(open.has("x.pdf"));
    assert_eq!(online_only(), 1);

    disk.download("x.pdf");
    disk.refuse("x.pdf");
    let before = dump(&open.index);
    open.watcher(&disk, &["x.pdf"]);
    assert_eq!(dump(&open.index), before);

    assert_eq!(open.catch_up(&disk).removed, 1);
    assert!(!open.has("x.pdf"));
    assert_eq!(online_only(), 0);
    assert_eq!(dump(&open.index), rebuilt(&disk));
    let again = open.catch_up(&disk);
    assert_eq!((again.upserted, again.removed), (0, 0), "{again:?}");

    disk.allow("x.pdf");
    open.catch_up(&disk);
    assert!(open.has("x.pdf"));
    assert_eq!(dump(&open.index), rebuilt(&disk));

    // One that has been read keeps its row, on either path.
    disk.write_at("x.pdf", b"%PDF, longer", OLD + 1);
    disk.refuse("x.pdf");
    let before = dump(&open.index);
    open.watcher(&disk, &["x.pdf"]);
    open.catch_up(&disk);
    assert_eq!(dump(&open.index), before);
}

#[test]
fn a_stopped_read_does_not_remove_a_downloaded_binary() {
    let disk = disk();
    disk.write("x.pdf", b"%PDF");
    disk.free("x.pdf");
    let open = built(&disk);
    disk.download("x.pdf");
    disk.stop();
    let before = dump(&open.index);
    assert_eq!(open.catch_up(&disk).removed, 0);
    assert_eq!(dump(&open.index), before);
}

#[test]
fn a_file_without_text_does_not_hold_the_window_back() {
    let disk = disk();
    let open = built(&disk);
    let started = now_ms();
    open.catch_up(&disk);
    let from = open.handle.caught_up_from_ms().expect("window");
    assert!(from >= started, "{from} < {started}");

    // A note that was read, changed and is refused now still does.
    disk.write_at("good.md", b"# Good, edited\n", OLD + 1);
    disk.refuse("good.md");
    open.catch_up(&disk);
    assert_eq!(open.handle.caught_up_from_ms().expect("window"), OLD + 1);
}
