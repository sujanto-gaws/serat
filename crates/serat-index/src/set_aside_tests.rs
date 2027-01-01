//! One bad operation is set aside and the rest is committed (task #423, rule 2;
//! FR-VLT-04, NFR-REL-01; TC-212 to TC-214, TC-223 to TC-225, TC-263).

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{Connection, OptionalExtension};
use serat_core::schema::{RawEntry, RawTypeNote, RawValue, TYPE_NOTE, declare};
use serat_core::{
    ByteRange, ContentHash, Field, FieldOwner, FieldSource, FieldValue, IndexError, IndexErrorKind,
    IndexOp, IndexWriter, LoadedNote, NoteKind, NoteMeta, NoteSource, ParsedNote, SourceEntry,
    UnreadReason, VaultError, VaultPath,
};

use crate::external::support::{DiskVault, LineParser};
use crate::external::{CatchUp, Reconciler};
use crate::incremental::IndexHandle;

/// `SQLite`'s result codes the tests simulate.
const ERROR: i32 = 1;
const IOERR: i32 = 10;
const FULL: i32 = 13;
const CONSTRAINT: i32 = 19;

const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    index: PathBuf,
    handle: IndexHandle,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("fixture");
        let root = dir.path().join("vault");
        std::fs::create_dir(&root).expect("root");
        let index = dir.path().join("index");
        let handle = open(&root, &index);
        Self {
            _dir: dir,
            root,
            index,
            handle,
        }
    }

    /// The operations in one batch, then a flush.
    fn store(&self, ops: impl IntoIterator<Item = IndexOp>) -> Result<(), IndexError> {
        let held = self.handle.fault_injector().hold();
        for op in ops {
            self.handle.writer().submit_blocking(op).expect("submit");
        }
        drop(held);
        self.handle.writer().flush()
    }

    fn db(&self) -> Connection {
        crate::schema::open(&crate::index_path(&self.index)).expect("reader")
    }

    fn row(&self, path: &str) -> Option<Row> {
        self.db()
            .query_row(
                "SELECT hash, unread_reason, title, size, mtime, id FROM notes WHERE path = ?1",
                [path],
                |r| {
                    Ok(Row {
                        hash: r.get(0)?,
                        unread: r.get(1)?,
                        title: r.get(2)?,
                        size: r.get(3)?,
                        mtime: r.get(4)?,
                        id: r.get(5)?,
                    })
                },
            )
            .optional()
            .expect("row")
    }

    /// How many blocks, fields and links the note at `path` has.
    fn contents(&self, path: &str) -> i64 {
        let id = self.row(path).expect("row").id;
        self.count(&format!(
            "SELECT (SELECT count(*) FROM blocks WHERE note_id = {id})
                  + (SELECT count(*) FROM fields WHERE note_id = {id})
                  + (SELECT count(*) FROM links WHERE src_note = {id})"
        ))
    }

    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |r| r.get(0)).expect("count")
    }

    fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).expect("sql");
    }

    /// `trigger` refuses as a constraint does, which is *Row*.
    fn refuse(&self, name: &str, before: &str, when: &str) {
        self.sql(&format!(
            "CREATE TRIGGER {name} BEFORE {before} WHEN {when}
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ));
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.root.join(path), text).expect("file");
    }

    fn compare(&self, started_at_ms: Option<i64>) {
        let source = DiskVault::new(&self.root);
        let entries = source.entries().expect("walk");
        Reconciler::new(&self.handle)
            .catch_up(
                &source,
                &LineParser::default(),
                &entries,
                CatchUp::PathsAndMtime,
                started_at_ms,
            )
            .expect("comparison");
    }

    fn unstored(&self) -> bool {
        self.handle.writer_status().troubles().unstored.is_some()
    }

    fn holding(&self) -> bool {
        self.handle.writer_status().holding()
    }
}

fn open(root: &std::path::Path, index: &std::path::Path) -> IndexHandle {
    crate::open::open_or_rebuild(
        root,
        index,
        &DiskVault::new(root),
        &LineParser::default(),
        &|_| {},
    )
    .expect("open")
    .0
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    hash: String,
    unread: Option<String>,
    title: String,
    size: i64,
    mtime: i64,
    id: i64,
}

fn path(path: &str) -> VaultPath {
    VaultPath::new(path).expect("path")
}

fn meta(at: &str, hash: u8, kind: NoteKind) -> NoteMeta {
    NoteMeta {
        path: path(at),
        kind,
        size: 1,
        mtime_ms: 1,
        hash: ContentHash::from_bytes([hash; 32]),
    }
}

fn upsert(at: &str, hash: u8, parsed: ParsedNote) -> IndexOp {
    IndexOp::UpsertNote {
        meta: meta(at, hash, NoteKind::Note),
        parsed: Box::new(parsed),
        unread: None,
    }
}

/// A note of `note_type` with one frontmatter value per `(key, literal)`.
fn note(at: &str, hash: u8, note_type: Option<&str>, values: &[(&str, &str)]) -> IndexOp {
    let range = ByteRange::new(0, 1);
    let fields = values
        .iter()
        .map(|&(key, value)| Field {
            key: key.to_owned(),
            value: FieldValue::Text(value.to_owned()),
            literals: vec![value.to_owned()],
            source: FieldSource::Frontmatter,
            range,
            value_range: range,
            block_ord: None,
            owner: FieldOwner::Note,
        })
        .collect();
    let parsed = ParsedNote {
        title: Some(format!("title of {at}")),
        note_type: note_type.map(str::to_owned),
        fields,
        ..ParsedNote::default()
    };
    upsert(at, hash, parsed)
}

fn plain(at: &str, hash: u8) -> IndexOp {
    note(at, hash, None, &[("k", "v")])
}

/// A type note declaring `name` with one field `pages` of `kind`.
fn type_note(at: &str, hash: u8, name: &str, kind: &str) -> IndexOp {
    let keys = [("name", "pages"), ("type", kind)]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), RawValue::Scalar(v.to_owned())))
        .collect();
    let raw = RawTypeNote {
        name: Some(name.to_owned()),
        fields: Some(vec![RawEntry {
            keys,
            broken: false,
        }]),
    };
    let parsed = ParsedNote {
        note_type: Some(TYPE_NOTE.to_owned()),
        declaration: Some(Box::new(declare(&raw, "stem"))),
        ..ParsedNote::default()
    };
    upsert(at, hash, parsed)
}

fn remove(at: &str) -> IndexOp {
    IndexOp::Remove { path: path(at) }
}

fn not_readable(at: &str, size: u64) -> IndexOp {
    IndexOp::UpsertNotReadable {
        path: path(at),
        size,
        mtime_ms: 1,
    }
}

fn not_local(at: &str) -> IndexOp {
    IndexOp::UpsertNotLocal {
        path: path(at),
        kind: NoteKind::Note,
        size: 1,
        mtime_ms: 1,
    }
}

fn is_by_name(row: &Row, title: &str) -> bool {
    row.hash == ZEROS && row.unread.as_deref() == Some("parser_failed") && row.title == title
}

/// TC-212.
#[test]
fn one_bad_operation_of_each_kind_is_set_aside_and_the_rest_stored() {
    let f = Fixture::new();
    f.store([
        plain("bad.md", 1),
        IndexOp::UpsertAsset {
            meta: meta("bad.pdf", 1, NoteKind::Asset),
        },
        plain("gone.md", 1),
        plain("touch.md", 1),
    ])
    .expect("stored");
    let (gone, touch) = (f.row("gone.md"), f.row("touch.md"));
    f.refuse(
        "t_note",
        "INSERT ON notes",
        &format!("new.path = 'bad.md' AND new.hash <> '{ZEROS}'"),
    );
    f.refuse("t_asset", "INSERT ON notes", "new.path = 'bad.pdf'");
    f.refuse("t_remove", "DELETE ON notes", "old.path = 'gone.md'");
    f.refuse("t_touch", "UPDATE ON notes", "old.path = 'touch.md'");

    f.store([
        plain("good.md", 2),
        plain("bad.md", 2),
        IndexOp::UpsertAsset {
            meta: meta("bad.pdf", 2, NoteKind::Asset),
        },
        remove("gone.md"),
        IndexOp::TouchMtime {
            path: path("touch.md"),
            hash: ContentHash::from_bytes([1; 32]),
            mtime_ms: 99,
        },
        plain("later.md", 2),
    ])
    .expect("set aside is not an error");

    assert!(f.row("good.md").is_some() && f.row("later.md").is_some());
    let bad = f.row("bad.md").expect("the row by name");
    assert!(is_by_name(&bad, "bad"), "{bad:?}");
    assert_eq!(f.contents("bad.md"), 0);
    assert_eq!(f.row("bad.pdf"), None);
    assert_eq!(f.row("gone.md"), gone);
    assert_eq!(f.row("touch.md"), touch);
    assert!(!f.holding() && !f.unstored());
    let reader = crate::read::Reader::open(&crate::index_path(&f.index));
    let checked = reader.expect("reader").note_check("bad.md");
    assert_eq!(checked.expect("check"), None);
}

/// TC-212: the comparison and the next opening try the note again, though its file has
/// the size and time of the row.
#[test]
fn a_note_by_name_is_read_again_by_a_comparison() {
    let f = Fixture::new();
    f.write("bad.md", "# Text\n");
    f.refuse(
        "t_note",
        "INSERT ON notes",
        &format!("new.path = 'bad.md' AND new.hash <> '{ZEROS}'"),
    );
    f.compare(None);
    let by_name = f.row("bad.md").expect("row");
    assert!(is_by_name(&by_name, "bad"), "{by_name:?}");
    f.sql("DROP TRIGGER t_note");

    let Fixture {
        _dir,
        root,
        index,
        handle,
    } = f;
    handle.close().expect("close");
    let handle = open(&root, &index);
    let f = Fixture {
        _dir,
        root,
        index,
        handle,
    };
    f.compare(None);
    let read = f.row("bad.md").expect("row");
    assert_eq!((read.size, read.mtime), (by_name.size, by_name.mtime));
    assert_eq!(read.unread, None);
    assert_ne!(read.hash, ZEROS);
}

/// TC-213, and TC-263 in a rebuild: at once, with an error the table does not name.
#[test]
fn a_bad_operation_does_not_fail_a_rebuild() {
    for code in [CONSTRAINT, ERROR] {
        let dir = tempfile::tempdir().expect("fixture");
        let (root, index) = (dir.path().join("vault"), dir.path().join("index"));
        std::fs::create_dir(&root).expect("root");
        std::fs::write(root.join("bad.md"), "# Bad\n").expect("file");
        std::fs::write(root.join("good.md"), "# Good\n").expect("file");
        // A trigger does not survive the new database. The hook lets the row by name
        // pass.
        crate::rebuild::FAIL_NEXT_BUILD.with(|next| next.set(Some(("bad.md", code))));
        let handle = open(&root, &index);
        let f = Fixture {
            _dir: dir,
            root,
            index,
            handle,
        };
        let bad = f.row("bad.md").expect("by name");
        assert!(is_by_name(&bad, "bad"), "{bad:?}");
        assert_ne!(f.row("good.md").expect("good").hash, ZEROS);
        f.compare(None);
        assert_ne!(f.row("bad.md").expect("read").hash, ZEROS);
    }
}

/// TC-214.
#[test]
fn where_the_row_by_name_fails_too_nothing_is_marked_closed() {
    let f = Fixture::new();
    f.write("a.md", "# A1\n");
    let file = f.root.join("a.md");
    let mtime = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .expect("mtime");
    let since_epoch = mtime.duration_since(SystemTime::UNIX_EPOCH).expect("epoch");
    let from = i64::try_from(since_epoch.as_millis()).expect("ms") - 1_000;
    f.compare(Some(from));
    let old = f.row("a.md").expect("row");
    f.write("a.md", "# A2\n");
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|file| file.set_modified(mtime))
        .expect("the same mtime");

    f.handle
        .fault_injector()
        .fail_operations_on(Some("a.md"), CONSTRAINT);
    f.compare(Some(from + 500_000));
    assert_eq!(f.row("a.md"), Some(old.clone()));
    assert!(f.unstored(), "the note is in no list");
    let unread = "SELECT count(*) FROM notes WHERE unread_reason IS NOT NULL";
    assert_eq!(f.count(unread), 0, "no row stands for it");
    assert_eq!(f.handle.caught_up_from_ms().expect("window"), from);

    let Fixture {
        _dir,
        root,
        index,
        handle,
    } = f;
    handle.close().expect("close");
    let handle = open(&root, &index);
    let f = Fixture {
        _dir,
        root,
        index,
        handle,
    };
    assert_eq!(f.count("SELECT clean_close FROM index_meta"), 0);
    f.compare(None);
    assert_ne!(f.row("a.md").expect("row").hash, old.hash);
}

/// TC-214 and TC-225: a note leaves the list of the unstored when a later operation for
/// it is committed, a `Remove` too.
#[test]
fn a_note_is_unstored_until_a_later_operation_for_it_is_committed() {
    let f = Fixture::new();
    let faults = f.handle.fault_injector();
    faults.fail_operations_on(Some("a.md"), CONSTRAINT);
    faults.fail_operations_on(Some("b.md"), CONSTRAINT);
    f.store([plain("a.md", 1), plain("b.md", 1)])
        .expect("set aside");
    assert!(f.unstored());
    faults.stop_failing();
    f.store([remove("a.md")]).expect("removed");
    assert!(f.unstored(), "b.md is still unstored");
    f.store([plain("b.md", 2)]).expect("stored");
    assert!(!f.unstored());
}

/// TC-223.
#[test]
fn a_second_pass_that_ends_early_sets_nothing_aside() {
    let f = Fixture::new();
    f.refuse(
        "t_note",
        "INSERT ON notes",
        &format!("new.path = 'bad.md' AND new.hash <> '{ZEROS}'"),
    );
    let faults = f.handle.fault_injector();

    for (round, (code, at_commit, kind)) in [
        (FULL, false, IndexErrorKind::Store),
        (CONSTRAINT, true, IndexErrorKind::Store),
    ]
    .into_iter()
    .enumerate()
    {
        let (bad, good) = (format!("bad{round}.md"), format!("good{round}.md"));
        f.sql(&format!(
            "DROP TRIGGER t_note;
             CREATE TRIGGER t_note BEFORE INSERT ON notes
             WHEN new.path = '{bad}' AND new.hash <> '{ZEROS}'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ));
        faults.fail_in_second_pass(code, at_commit);
        let error = f
            .store([plain(&bad, 1), plain(&good, 1)])
            .expect_err("held");
        assert_eq!(error.kind(), kind, "{error:?}");
        assert_eq!(f.row(&bad), None, "nothing of the pass stays");
        assert_eq!(f.row(&good), None);
        faults.stop_failing();
        f.handle.writer().flush().expect("the next try");
        assert!(is_by_name(
            &f.row(&bad).expect("row"),
            &format!("bad{round}")
        ));
        assert!(f.row(&good).is_some());
        assert!(!f.unstored());
    }
}

/// TC-223: the lock is taken between the passes.
#[test]
fn a_lock_between_the_passes_sets_nothing_aside() {
    let f = Fixture::new();
    f.refuse(
        "t_note",
        "INSERT ON notes",
        &format!("new.path = 'bad.md' AND new.hash <> '{ZEROS}'"),
    );
    let other = f.db();
    let (locked, taken) = mpsc::channel();
    f.handle.fault_injector().before_the_second_pass(move || {
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        locked.send(other).expect("send");
    });
    let error = f
        .store([plain("bad.md", 1), plain("good.md", 1)])
        .expect_err("held");
    assert_eq!(error.kind(), IndexErrorKind::Locked);
    let other = taken.try_recv().expect("the second pass ran");
    assert_eq!(f.row("bad.md"), None);
    assert_eq!(f.row("good.md"), None);
    other.execute_batch("ROLLBACK").expect("unlock");
    f.handle.writer().flush().expect("stored");
    assert!(is_by_name(&f.row("bad.md").expect("row"), "bad"));
    assert!(f.row("good.md").is_some());
}

/// TC-239: a close does not wait out the busy timeout for the second pass.
#[test]
fn a_close_does_not_wait_long_for_the_second_pass() {
    let f = Fixture::new();
    f.refuse("t_note", "INSERT ON notes", "new.path = 'bad.md'");
    let other = f.db();
    let (locked, taken) = mpsc::channel();
    f.handle.fault_injector().before_the_second_pass(move || {
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        locked.send(other).expect("send");
    });
    // Held so that the batch is committed by the close and by nothing before it.
    let held = f.handle.fault_injector().hold();
    f.handle
        .writer()
        .submit_blocking(plain("bad.md", 1))
        .expect("submit");
    let Fixture {
        _dir,
        root: _root,
        index,
        handle,
    } = f;
    let faults = handle.fault_injector();
    let closing = std::thread::spawn(move || {
        let started = Instant::now();
        let result = handle.close();
        (result, started.elapsed())
    });
    std::thread::sleep(Duration::from_millis(200));
    drop(held);
    let (result, took) = closing.join().expect("close");
    drop(faults);
    assert!(result.is_err(), "the batch could not be stored");
    assert!(took < Duration::from_millis(2_200), "{took:?}");
    let other = taken.try_recv().expect("the second pass ran");
    other.execute_batch("ROLLBACK").expect("unlock");
    let db = crate::schema::open(&crate::index_path(&index)).expect("reader");
    let left: (i64, i64) = db
        .query_row(
            "SELECT clean_close, (SELECT count(*) FROM notes) FROM index_meta",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("meta");
    assert_eq!(left, (0, 0));
}

/// TC-224.
#[test]
fn a_type_note_set_aside_leaves_no_declaration_behind() {
    let f = Fixture::new();
    f.store([
        type_note("book.md", 1, "book", "number"),
        note("film1.md", 1, Some("film"), &[("pages", "7")]),
    ])
    .expect("stored");
    f.refuse(
        "t_types",
        "INSERT ON types",
        "new.note_id IN (SELECT id FROM notes WHERE path = 'book.md')",
    );
    f.store([
        type_note("film.md", 2, "film", "number"),
        type_note("book.md", 2, "book", "text"),
        note("b.md", 1, Some("book"), &[("pages", "10")]),
    ])
    .expect("set aside");
    f.handle.writer().flush().expect("re-coerced");

    assert!(is_by_name(&f.row("book.md").expect("row"), "book"));
    assert_eq!(f.count("SELECT count(*) FROM types WHERE name = 'book'"), 0);
    let number = |note: &str| {
        f.count(&format!(
            "SELECT count(val_num) FROM fields JOIN notes ON notes.id = note_id
              WHERE path = '{note}' AND key = 'pages'"
        ))
    };
    assert_eq!(number("b.md"), 0, "read by no declaration");
    let waited = Instant::now();
    while number("film1.md") != 1 {
        assert!(waited.elapsed() < Duration::from_secs(30), "not re-coerced");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// TC-224: with the row by name failing too, the earlier declaration holds.
#[test]
fn a_type_note_that_cannot_be_replaced_keeps_its_declaration() {
    let f = Fixture::new();
    f.store([type_note("book.md", 1, "book", "number")])
        .expect("stored");
    f.handle
        .fault_injector()
        .fail_operations_on(Some("book.md"), CONSTRAINT);
    f.store([
        type_note("book.md", 2, "book", "text"),
        note("b.md", 1, Some("book"), &[("pages", "10")]),
    ])
    .expect("set aside");
    assert_eq!(f.count("SELECT count(*) FROM types WHERE name = 'book'"), 1);
    assert_eq!(
        f.count(
            "SELECT count(val_num) FROM fields JOIN notes ON notes.id = note_id
              WHERE path = 'b.md'"
        ),
        1
    );
}

/// TC-225 (a) and (b).
#[test]
fn a_rename_and_an_online_only_upsert_are_set_aside() {
    let f = Fixture::new();
    f.store([plain("a.md", 1), plain("b.md", 2), plain("full.md", 1)])
        .expect("stored");
    let (a, full) = (f.row("a.md"), f.row("full.md"));
    f.refuse("t_rename", "UPDATE OF path ON notes", "new.path = 'b.md'");
    f.refuse("t_local", "INSERT ON notes", "new.local = 0");
    f.store([
        IndexOp::Rename {
            from: path("a.md"),
            to: path("b.md"),
        },
        not_local("full.md"),
        not_local("none.md"),
        plain("good.md", 1),
    ])
    .expect("set aside");
    assert_eq!(f.row("a.md"), a);
    assert_eq!(f.row("b.md"), None);
    assert_eq!(f.row("full.md"), full);
    assert_eq!(f.row("none.md"), None);
    assert!(f.row("good.md").is_some() && !f.unstored() && !f.holding());
}

/// TC-225 (a): the row at the new path goes, so the comparison reads the moved file
/// though its size and time are those of the row that was there, outside the window.
#[test]
fn a_rename_set_aside_leaves_the_comparison_to_read_the_new_path() {
    let f = Fixture::new();
    f.write("a.md", "# A\n");
    f.write("b.md", "# B\n");
    let then = SystemTime::now() - Duration::from_secs(3_600);
    for file in ["a.md", "b.md"] {
        std::fs::File::options()
            .write(true)
            .open(f.root.join(file))
            .and_then(|file| file.set_modified(then))
            .expect("mtime");
    }
    let now = || {
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        i64::try_from(since.expect("epoch").as_millis()).expect("ms")
    };
    f.compare(Some(now()));
    let moved = f.row("a.md").expect("row").hash;
    std::fs::rename(f.root.join("a.md"), f.root.join("b.md")).expect("move");
    f.refuse("t_rename", "UPDATE OF path ON notes", "new.path = 'b.md'");
    f.store([IndexOp::Rename {
        from: path("a.md"),
        to: path("b.md"),
    }])
    .expect("set aside");
    assert!(f.row("a.md").is_some() && f.row("b.md").is_none());

    f.compare(Some(now()));
    assert_eq!(f.row("a.md"), None);
    assert_eq!(f.row("b.md").expect("row").hash, moved);
}

/// TC-225 (c): a note the disk refused has no second row to try.
#[test]
fn an_unreadable_note_that_cannot_be_stored_keeps_what_there_was() {
    let f = Fixture::new();
    f.store([not_local("online.md"), not_readable("older.md", 1)])
        .expect("stored");
    let (online, older) = (f.row("online.md"), f.row("older.md"));
    let unread = "SELECT count(*) FROM notes WHERE unread_reason IS NOT NULL";
    assert_eq!(f.count(unread), 1);
    f.refuse(
        "t_note",
        "INSERT ON notes",
        "new.unread_reason = 'not_readable'",
    );
    for at in ["none.md", "online.md", "older.md"] {
        f.store([not_readable(at, 2)]).expect("set aside");
    }
    assert_eq!(f.row("none.md"), None);
    assert_eq!(f.row("online.md"), online);
    assert_eq!(f.row("older.md"), older);
    assert_eq!(f.count(unread), 1);
    assert!(f.unstored());
    f.sql("DROP TRIGGER t_note");
    f.store([not_readable("none.md", 2), not_readable("online.md", 2)])
        .expect("stored");
    assert!(f.unstored());
    f.store([remove("older.md")]).expect("removed");
    assert!(!f.unstored());
    assert_eq!(
        f.row("none.md").expect("row").unread.as_deref(),
        Some(UnreadReason::NotReadable.as_str())
    );
}

/// An error the table of kinds does not name, from the note's operation and not from
/// its row by name: `json` raises `SQLITE_ERROR`.
fn refuse_unnamed(f: &Fixture) {
    f.sql(&format!(
        "CREATE TRIGGER t_note BEFORE INSERT ON notes
         WHEN new.path = 'bad.md' AND new.hash <> '{ZEROS}'
         BEGIN SELECT json('{{'); END;"
    ));
}

const AGED: Duration = Duration::from_secs(5);

/// TC-263.
#[test]
fn an_unnamed_error_is_set_aside_once_the_batch_has_stood() {
    let f = Fixture::new();
    refuse_unnamed(&f);
    let faults = f.handle.fault_injector();
    let (ran, passes) = mpsc::channel();
    faults.before_the_second_pass(move || ran.send(()).expect("send"));
    let error = f
        .store([plain("bad.md", 1), plain("good.md", 1)])
        .expect_err("held");
    assert!(error.unnamed(), "{error:?}");
    assert!(passes.try_recv().is_err(), "no second pass before 5 s");
    assert_eq!(f.row("good.md"), None);

    faults.age_held_batch(AGED);
    f.handle.writer().flush().expect("set aside");
    passes.try_recv().expect("the second pass ran");
    assert!(is_by_name(&f.row("bad.md").expect("row"), "bad"));
    assert!(f.row("good.md").is_some() && !f.unstored() && !f.holding());
    // Nothing of the test note stays.
    assert_eq!(f.count("SELECT count(*) FROM notes"), 2);
    assert_eq!(
        f.count("SELECT count(*) FROM blocks_fts WHERE blocks_fts MATCH 'serattestnote'"),
        0
    );
    assert_eq!(
        f.count("SELECT count(*) FROM fields WHERE key = 'serat-test'"),
        0
    );
}

/// TC-263: where the test note fails too, the fault is not one operation's.
#[test]
fn nothing_is_set_aside_while_everything_fails() {
    for (on, code) in [(None, ERROR), (Some("bad.md"), IOERR)] {
        let f = Fixture::new();
        let faults = f.handle.fault_injector();
        faults.fail_operations_on(on, code);
        f.store([plain("bad.md", 1), plain("good.md", 1)])
            .expect_err("held");
        faults.age_held_batch(AGED);
        f.handle.writer().flush().expect_err("still held");
        assert!(f.holding() && !f.unstored());
        assert_eq!(f.count("SELECT count(*) FROM notes"), 0);
        faults.stop_failing();
        f.handle.writer().flush().expect("stored");
        assert_ne!(f.row("bad.md").expect("row").hash, ZEROS);
    }
}

/// TC-263: a *Row* pass before 5 s ends at an unnamed error.
#[test]
fn a_row_pass_before_five_seconds_ends_at_an_unnamed_error() {
    let f = Fixture::new();
    f.refuse("t_row", "INSERT ON notes", "new.path = 'row.md'");
    refuse_unnamed(&f);
    let error = f
        .store([plain("row.md", 1), plain("bad.md", 1), plain("good.md", 1)])
        .expect_err("held");
    assert!(error.unnamed(), "{error:?}");
    assert_eq!(f.count("SELECT count(*) FROM notes"), 0);
    f.handle.fault_injector().age_held_batch(AGED);
    f.handle.writer().flush().expect("set aside");
    assert!(f.row("good.md").is_some());
    assert!(is_by_name(&f.row("bad.md").expect("row"), "bad"));
}

/// TC-263: not at a close, however long the batch has stood.
#[test]
fn a_close_sets_no_unnamed_error_aside() {
    let f = Fixture::new();
    refuse_unnamed(&f);
    f.store([plain("bad.md", 1), plain("good.md", 1)])
        .expect_err("held");
    let faults = f.handle.fault_injector();
    // The writer is stopped with the close in hand, so no retry runs once it is aged.
    let held = faults.hold();
    let Fixture {
        _dir,
        root: _root,
        index,
        handle,
    } = f;
    let closing = std::thread::spawn(move || handle.close());
    std::thread::sleep(Duration::from_millis(200));
    faults.age_held_batch(AGED);
    drop(held);
    closing.join().expect("close").expect_err("not stored");
    let db = crate::schema::open(&crate::index_path(&index)).expect("reader");
    let count: i64 = db
        .query_row("SELECT count(*) FROM notes", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 0);
}

/// A file dated an hour ago, so that no window covers for it.
fn old_file(f: &Fixture, at: &str, text: &str) -> SystemTime {
    let then = SystemTime::now() - Duration::from_secs(3_600);
    f.write(at, text);
    std::fs::File::options()
        .write(true)
        .open(f.root.join(at))
        .and_then(|file| file.set_modified(then))
        .expect("mtime");
    then
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    i64::try_from(since.expect("epoch").as_millis()).expect("ms")
}

/// A watcher's round over `paths`, or with none a comparison of the vault.
fn round(f: &Fixture, paths: Option<&[&str]>) {
    match paths {
        Some(paths) => {
            let paths: Vec<VaultPath> = paths.iter().map(|at| path(at)).collect();
            Reconciler::new(&f.handle)
                .index_paths(
                    &DiskVault::new(&f.root),
                    &LineParser::default(),
                    &|_, _| false,
                    &paths,
                )
                .expect("round");
        }
        None => f.compare(Some(now_ms())),
    }
}

/// TC-225 (d): a note without a row is unstored, and its file is renamed or deleted, or
/// goes with its folder.
#[test]
fn an_unstored_note_whose_file_has_gone_leaves_the_list() {
    for watched in [true, false] {
        for (at, then) in [("a.md", Some("b.md")), ("a.md", None), ("dir/a.md", None)] {
            let f = Fixture::new();
            std::fs::create_dir(f.root.join("dir")).expect("folder");
            old_file(&f, at, "# A\n");
            let faults = f.handle.fault_injector();
            faults.fail_operations_on(Some(at), CONSTRAINT);
            round(&f, watched.then_some(&[at][..]));
            assert!(f.unstored() && f.row(at).is_none());
            faults.stop_failing();

            let mut paths = vec![at];
            match then {
                Some(to) => {
                    std::fs::rename(f.root.join(at), f.root.join(to)).expect("rename");
                    paths.push(to);
                }
                None if at.contains('/') => {
                    std::fs::remove_dir_all(f.root.join("dir")).expect("delete");
                    paths = vec!["dir"];
                }
                None => std::fs::remove_file(f.root.join(at)).expect("delete"),
            }
            round(&f, watched.then_some(&paths[..]));
            assert!(!f.unstored(), "{at} {then:?} watched={watched}");
            if let Some(to) = then {
                assert!(f.row(to).is_some());
            }
        }
    }
}

/// TC-225 (e): the file gets back the bytes, size and time its row has.
#[test]
fn an_unstored_note_whose_row_fits_again_leaves_the_list() {
    for watched in [true, false] {
        let f = Fixture::new();
        let then = old_file(&f, "a.md", "# A1\n");
        f.compare(Some(now_ms()));
        let row = f.row("a.md").expect("row");

        f.write("a.md", "# A2\n");
        let faults = f.handle.fault_injector();
        faults.fail_operations_on(Some("a.md"), CONSTRAINT);
        round(&f, watched.then_some(&["a.md"][..]));
        assert!(f.unstored());
        assert_eq!(f.row("a.md"), Some(row.clone()));
        faults.stop_failing();

        f.write("a.md", "# A1\n");
        std::fs::File::options()
            .write(true)
            .open(f.root.join("a.md"))
            .and_then(|file| file.set_modified(then))
            .expect("the time it had");
        round(&f, watched.then_some(&["a.md"][..]));
        assert!(!f.unstored(), "watched={watched}");
        assert_eq!(f.row("a.md"), Some(row));
    }
}

/// One batch with two operations on a note: the later one says whether it is unstored.
#[test]
fn the_order_in_a_batch_decides_whether_a_note_is_unstored() {
    let f = Fixture::new();
    // Refuses the upsert of this size and its row by name, which has the size too.
    f.refuse(
        "t_note",
        "INSERT ON notes",
        "new.path = 'a.md' AND new.size = 7",
    );
    let refused = || {
        let IndexOp::UpsertNote {
            mut meta,
            parsed,
            unread,
        } = plain("a.md", 2)
        else {
            unreachable!("a note");
        };
        meta.size = 7;
        IndexOp::UpsertNote {
            meta,
            parsed,
            unread,
        }
    };
    f.store([refused(), plain("a.md", 1)])
        .expect("stored later");
    assert!(!f.unstored());
    assert_eq!(f.row("a.md").expect("row").size, 1);
    f.store([refused(), remove("a.md")]).expect("removed later");
    assert!(!f.unstored());
    assert_eq!(f.row("a.md"), None);
    f.store([plain("a.md", 1), refused()]).expect("set aside");
    assert!(f.unstored(), "the later one is not there");
}

fn listed(f: &Fixture) -> Vec<String> {
    let paths = f.handle.writer_status().unstored();
    paths.iter().map(|at| at.as_str().to_owned()).collect()
}

/// TC-225: a round over a folder takes up the listed notes in that folder and no
/// others. `dir.md` starts with the folder's name and is not in it.
#[test]
fn a_folder_round_takes_up_the_listed_notes_of_that_folder_only() {
    let f = Fixture::new();
    std::fs::create_dir(f.root.join("dir")).expect("folder");
    old_file(&f, "dir.md", "# A1\n");
    f.compare(Some(now_ms()));
    old_file(&f, "dir.md", "# A longer text\n");
    old_file(&f, "dir/new.md", "# B\n");
    let faults = f.handle.fault_injector();
    faults.fail_operations_on(Some("dir.md"), CONSTRAINT);
    faults.fail_operations_on(Some("dir/new.md"), CONSTRAINT);
    round(&f, Some(&["dir.md", "dir/new.md"]));
    assert_eq!(listed(&f), ["dir.md", "dir/new.md"]);
    let outside = f.row("dir.md").expect("the earlier row");
    faults.stop_failing();

    std::fs::remove_dir_all(f.root.join("dir")).expect("delete");
    Reconciler::new(&f.handle)
        .reconcile_dir(
            &DiskVault::new(&f.root),
            &LineParser::default(),
            &path("dir"),
            &[],
        )
        .expect("round");
    assert_eq!(listed(&f), ["dir.md"]);
    assert_eq!(f.row("dir.md"), Some(outside));
}

/// TC-225: an online-only file whose row already fits gets its operation all the same.
#[test]
fn an_unstored_online_only_note_whose_row_fits_leaves_the_list() {
    let f = Fixture::new();
    f.write("a.md", "# A\n");
    let source = DiskVault::new(&f.root);
    let mut entries = source.entries().expect("walk");
    entries[0].local = Some(false);
    let compare = || {
        Reconciler::new(&f.handle)
            .catch_up(
                &source,
                &LineParser::default(),
                &entries,
                CatchUp::PathsAndMtime,
                None,
            )
            .expect("comparison");
    };
    compare();
    let row = f.row("a.md").expect("the path-only row");
    let faults = f.handle.fault_injector();
    faults.fail_operations_on(Some("a.md"), CONSTRAINT);
    f.store([plain("a.md", 1)]).expect("set aside");
    assert_eq!(listed(&f), ["a.md"]);
    assert_eq!(f.row("a.md"), Some(row));
    faults.stop_failing();
    compare();
    assert!(listed(&f).is_empty());
}

/// The vault's files, of which `refused` cannot be read.
struct Refusing<'a> {
    disk: DiskVault,
    refused: &'a str,
}

impl NoteSource for Refusing<'_> {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        self.disk.entries()
    }

    fn load(&self, at: &VaultPath) -> Result<LoadedNote, VaultError> {
        if at.as_str() == self.refused {
            return Err(VaultError::Io {
                path: self.refused.to_owned(),
                message: "refused".to_owned(),
            });
        }
        self.disk.load(at)
    }
}

/// TC-225: a listed note that the disk refuses. It stays listed where nothing is sent
/// for it: older text is kept, and a watcher's round makes no new row.
#[test]
fn a_listed_note_that_cannot_be_read_leaves_the_list_unless_nothing_is_sent() {
    #[derive(Debug, Clone, Copy)]
    enum Earlier {
        Nothing,
        Text,
        NotReadable,
        ByName,
        OnlineOnly,
    }
    use Earlier::{ByName, NotReadable, Nothing, OnlineOnly, Text};

    for watched in [true, false] {
        for earlier in [Nothing, Text, NotReadable, ByName, OnlineOnly] {
            let f = Fixture::new();
            old_file(&f, "a.md", "# A\n");
            match earlier {
                Nothing => {}
                Text => f.store([plain("a.md", 1)]).expect("stored"),
                // The row that fits the file, so that only the list has it sent again.
                NotReadable => {
                    let file = DiskVault::new(&f.root).entries().expect("walk").remove(0);
                    f.store([IndexOp::UpsertNotReadable {
                        path: file.path,
                        size: file.size,
                        mtime_ms: file.mtime_ms,
                    }])
                    .expect("stored");
                }
                ByName => {
                    f.refuse(
                        "t_note",
                        "INSERT ON notes",
                        &format!("new.hash <> '{ZEROS}'"),
                    );
                    f.store([plain("a.md", 1)]).expect("set aside");
                    f.sql("DROP TRIGGER t_note");
                    assert_eq!(f.row("a.md").expect("row").hash, ZEROS);
                }
                OnlineOnly => f.store([not_local("a.md")]).expect("stored"),
            }
            let row = f.row("a.md");
            let faults = f.handle.fault_injector();
            faults.fail_operations_on(Some("a.md"), CONSTRAINT);
            f.store([plain("a.md", 2)]).expect("set aside");
            assert_eq!(listed(&f), ["a.md"]);
            assert_eq!(f.row("a.md"), row);
            faults.stop_failing();

            let source = Refusing {
                disk: DiskVault::new(&f.root),
                refused: "a.md",
            };
            let (reconciler, parser) = (Reconciler::new(&f.handle), LineParser::default());
            if watched {
                let paths = [path("a.md")];
                reconciler
                    .index_paths(&source, &parser, &|_, _| false, &paths)
                    .expect("round");
            } else {
                let entries = source.entries().expect("walk");
                reconciler
                    .catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
                    .expect("comparison");
            }
            let stays = matches!(earlier, Text) || (watched && matches!(earlier, Nothing));
            assert_eq!(
                !listed(&f).is_empty(),
                stays,
                "{earlier:?} watched={watched}"
            );
        }
    }
}
