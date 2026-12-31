//! Online-only files (ADR-0018 items 6 to 8, C4, C5; FR-VLT-12, FR-VLT-02, C-02):
//! indexing never reads one, its row is path-only, and the index always equals what a
//! rebuild would produce from the disk now.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serat_core::{
    ContentHash, IndexWriter as _, LoadedNote, NoteKind, NoteMeta, NoteSource, SourceEntry,
    VaultError, VaultPath,
};
use serat_index::external::{CatchUp, Reconciler};
use serat_index::{IndexHandle, rebuild, schema};

mod support;

use support::{LineParser, SpyEcho};

#[derive(Default)]
struct State {
    files: BTreeMap<String, (Vec<u8>, i64)>,
    away: BTreeSet<String>,
    /// Every `load`, by path.
    loads: Vec<String>,
}

/// A vault some of whose files are online-only. It holds no bytes for those: `load`
/// refuses, with what the real gate's refusal carries.
#[derive(Default)]
struct Cloud(Mutex<State>);

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(since.as_millis()).expect("millis")
}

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

impl Cloud {
    /// Written now, so every file is inside the next catch-up's racy window.
    fn write(&self, at: &str, body: &str) {
        let mut state = self.0.lock().unwrap();
        state
            .files
            .insert(at.to_owned(), (body.as_bytes().to_vec(), now_ms()));
    }

    fn remove(&self, at: &str) {
        self.0.lock().unwrap().files.remove(at);
    }

    fn free(&self, at: &[&str]) {
        let mut state = self.0.lock().unwrap();
        state.away.extend(at.iter().map(|p| (*p).to_owned()));
    }

    fn download(&self, at: &str) {
        self.0.lock().unwrap().away.remove(at);
    }

    fn take_loads(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().loads)
    }
}

impl NoteSource for Cloud {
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
        let mut state = self.0.lock().unwrap();
        state.loads.push(at.to_string());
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

const FILES: [(&str, &str); 4] = [
    ("d/a.md", "# A\n[[b]]\nstatus:: open\n- [ ] do it\n"),
    ("d/b.md", "[[d/a]]\n"),
    ("d/x.pdf", "%PDF"),
    ("d/x.pdf.md", "sidecar\n"),
];
const AWAY: [&str; 3] = ["d/a.md", "d/x.pdf", "d/x.pdf.md"];

fn cloud() -> Cloud {
    let cloud = Cloud::default();
    for (at, body) in FILES {
        cloud.write(at, body);
    }
    cloud
}

/// Every row, in every column but the ids.
fn dump(index: &std::path::Path) -> Vec<String> {
    let conn = schema::open(&serat_index::index_path(index)).expect("open");
    let mut out = Vec::new();
    for sql in [
        "SELECT quote(path), quote(file_name), quote(path_fold), quote(file_name_fold),
                quote(title), quote(type), quote(kind), quote(asset_path), quote(sidecar_path),
                quote(mtime), quote(size), quote(hash), quote(local), quote(word_count)
           FROM notes ORDER BY path",
        "SELECT quote(n.path), quote(a.mime), quote(a.bytes), quote(a.extract_state)
           FROM assets a JOIN notes n ON n.id = a.note_id ORDER BY n.path",
        "SELECT quote(n.path), quote(b.ord), quote(b.text)
           FROM blocks b JOIN notes n ON n.id = b.note_id ORDER BY n.path, b.ord",
        "SELECT quote(n.path), quote(f.key), quote(f.val_text)
           FROM fields f JOIN notes n ON n.id = f.note_id ORDER BY n.path, f.key",
        "SELECT quote(s.path), quote(l.dst_path), quote(d.path)
           FROM links l JOIN notes s ON s.id = l.src_note
                LEFT JOIN notes d ON d.id = l.dst_note ORDER BY s.path, l.dst_path",
        "SELECT quote(n.path), quote(t.text)
           FROM tasks t JOIN notes n ON n.id = t.note_id ORDER BY n.path",
        "SELECT quote(note_count) FROM index_meta",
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

fn rebuilt(cloud: &Cloud) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let index = dir.path().join(".serat");
    let report = rebuild(cloud, &LineParser::default(), dir.path(), &index).expect("rebuild");
    assert_eq!(report.skipped, 0, "a not-local file is not a skipped one");
    cloud.take_loads();
    dump(&index)
}

struct Open {
    _dir: tempfile::TempDir,
    index: std::path::PathBuf,
    handle: IndexHandle,
    parser: LineParser,
}

/// An index built by a rebuild of `cloud` as it is now.
fn built(cloud: &Cloud) -> Open {
    let dir = tempfile::tempdir().expect("temp dir");
    let index = dir.path().join(".serat");
    let parser = LineParser::default();
    rebuild(cloud, &parser, dir.path(), &index).expect("rebuild");
    cloud.take_loads();
    Open {
        handle: IndexHandle::open(&index).expect("open"),
        _dir: dir,
        index,
        parser,
    }
}

impl Open {
    fn catch_up(&self, cloud: &Cloud) -> serat_index::external::Outcome {
        Reconciler::new(&self.handle)
            .catch_up(
                cloud,
                &self.parser,
                &cloud.entries().expect("entries"),
                CatchUp::PathsAndMtime,
                Some(now_ms()),
            )
            .expect("catch up")
    }
}

#[test]
fn indexing_never_loads_a_not_local_file() {
    let marked = |loads: Vec<String>| -> Vec<String> {
        loads
            .into_iter()
            .filter(|at| AWAY.contains(&at.as_str()))
            .collect()
    };
    let none = Vec::<String>::new();
    let paths: Vec<VaultPath> = FILES.iter().map(|(at, _)| path(at)).collect();

    // Rebuild.
    let cloud = cloud();
    cloud.free(&AWAY);
    let dir = tempfile::tempdir().expect("temp dir");
    let index = dir.path().join(".serat");
    rebuild(&cloud, &LineParser::default(), dir.path(), &index).expect("rebuild");
    assert_eq!(marked(cloud.take_loads()), none);
    let truth = dump(&index);
    for at in AWAY {
        let rows = truth
            .iter()
            .filter(|row| row.starts_with(&format!("'{at}'|")) && row.contains("|''|0|"));
        assert_eq!(rows.count(), 1, "one path-only row for {at}: {truth:?}");
    }
    let handle = IndexHandle::open(&index).expect("open");
    assert_eq!(handle.not_local_count().expect("count"), 3);
    drop(handle);

    // Catch-up and directory reconciliation, with the rows inside the racy window,
    // both unchanged and demoting.
    for start_local in [false, true] {
        for directory in [false, true] {
            let cloud = self::cloud();
            if !start_local {
                cloud.free(&AWAY);
            }
            let open = built(&cloud);
            cloud.free(&AWAY);
            if directory {
                Reconciler::new(&open.handle)
                    .reconcile_dir(
                        &cloud,
                        &open.parser,
                        &path("d"),
                        &cloud.entries().expect("entries"),
                    )
                    .expect("reconcile");
            } else {
                let outcome = open.catch_up(&cloud);
                assert_eq!(outcome.upserted, if start_local { 3 } else { 0 });
                assert_eq!(outcome.unreadable, 0);
            }
            assert_eq!(marked(cloud.take_loads()), none);
            assert_eq!(dump(&open.index), rebuilt(&cloud));
        }
    }

    // `index_paths` and `apply` have only a path: they may ask, and are refused.
    for older_row in [false, true] {
        for save_path in [false, true] {
            let cloud = self::cloud();
            if !older_row {
                for at in AWAY {
                    cloud.remove(at);
                }
            }
            let open = built(&cloud);
            for (at, body) in FILES {
                if AWAY.contains(&at) {
                    cloud.write(at, &format!("{body}more\n"));
                }
            }
            cloud.free(&AWAY);
            if save_path {
                let echo = SpyEcho::default();
                for at in &paths {
                    open.handle
                        .apply(&cloud, &open.parser, &echo, at)
                        .expect("apply");
                }
                open.handle.writer().flush().expect("flush");
                let recorded = echo.recorded.lock().unwrap();
                assert!(recorded.iter().all(|(p, _)| !AWAY.contains(&p.as_str())));
            } else {
                Reconciler::new(&open.handle)
                    .index_paths(&cloud, &open.parser, &|_, _| false, &paths)
                    .expect("index");
            }
            assert_eq!(
                dump(&open.index),
                rebuilt(&cloud),
                "{older_row} {save_path}"
            );
        }
    }
}

#[test]
fn the_index_after_any_locality_change_equals_a_rebuild() {
    let cloud = cloud();
    let open = built(&cloud);

    // Freeing space demotes.
    cloud.free(&AWAY);
    open.catch_up(&cloud);
    assert_eq!(dump(&open.index), rebuilt(&cloud));

    // A remote edit to a not-local file stays path-only.
    cloud.write(
        "d/a.md",
        "edited elsewhere, longer than before, and not here\n",
    );
    open.catch_up(&cloud);
    assert_eq!(cloud.take_loads(), vec!["d/b.md"]);
    assert_eq!(dump(&open.index), rebuilt(&cloud));

    // Becoming local is read though mtime and size are those of the row.
    for at in AWAY {
        cloud.download(at);
    }
    let outcome = open.catch_up(&cloud);
    assert_eq!(outcome.upserted, 3);
    assert_eq!(dump(&open.index), rebuilt(&cloud));

    // And through a directory reconciliation, which has no racy window: only the
    // row's `local = 0` makes the file a candidate.
    cloud.free(&AWAY);
    open.catch_up(&cloud);
    for at in AWAY {
        cloud.download(at);
    }
    let outcome = Reconciler::new(&open.handle)
        .reconcile_dir(
            &cloud,
            &open.parser,
            &path("d"),
            &cloud.entries().expect("entries"),
        )
        .expect("reconcile");
    assert_eq!(outcome.upserted, 3);
    assert_eq!(dump(&open.index), rebuilt(&cloud));

    // Deleting a not-local file removes its row.
    cloud.free(&AWAY);
    open.catch_up(&cloud);
    cloud.remove("d/a.md");
    assert_eq!(open.catch_up(&cloud).removed, 1);
    assert_eq!(dump(&open.index), rebuilt(&cloud));
}

#[test]
fn an_online_only_note_has_this_row() {
    // The whole row, written out: comparing with a rebuild cannot see it change. The
    // golden hash has no such row either, so a change here needs a new INDEX_VERSION.
    let cloud = cloud();
    cloud.free(&AWAY);
    let open = built(&cloud);
    let conn = schema::open(&serat_index::index_path(&open.index)).expect("open");
    let row: String = conn
        .query_row(
            "SELECT concat_ws('|', quote(path), quote(file_name), quote(path_fold),
                    quote(file_name_fold), quote(title), quote(type), quote(lens),
                    quote(folder_tier), quote(kind), quote(asset_path), quote(sidecar_path),
                    quote(size), quote(hash), quote(local), quote(word_count),
                    quote(unread_reason),
                    (SELECT count(*) FROM blocks WHERE note_id = notes.id),
                    (SELECT count(*) FROM fields WHERE note_id = notes.id),
                    (SELECT count(*) FROM links WHERE src_note = notes.id),
                    (SELECT count(*) FROM tasks WHERE note_id = notes.id))
               FROM notes WHERE path = 'd/a.md'",
            [],
            |row| row.get(0),
        )
        .expect("row");
    assert_eq!(
        row,
        "'d/a.md'|'a.md'|'d/a.md'|'a.md'|'a'|NULL|NULL|NULL|'note'|NULL|NULL|36|''|0|0|NULL|0|0|0|0",
        "a change to an online-only row needs a new INDEX_VERSION"
    );
}
