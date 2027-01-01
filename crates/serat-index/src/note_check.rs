//! The two reads behind the IPC commands `note_warnings` and `type_registry`
//! (FR-STR-01, FR-STR-02, FR-EDT-05, FR-VIW-08, US-09; ADR-0021; architecture §5.6,
//! tasks #365 and #370). Fixed statements (C-03), no file is read, and neither scans
//! `notes` or `fields`.
//!
//! The caps of `contracts/ipc.rs` are applied here: [`MAX_WARNINGS`],
//! [`MAX_WARNING_BYTES`], [`MAX_VALUE_CHARS`], [`MAX_PROBLEMS`],
//! [`MAX_PROBLEM_CHARS`] and [`MAX_REGISTRY_BYTES`]. A character is a Unicode scalar
//! value, and no name is cut. What is read before a cap applies is bounded by the files
//! concerned: one note's field rows, the declarations, or the stored problems of one
//! type note.

use rusqlite::{OptionalExtension, params};
use serat_core::schema::{FieldSpec, TYPE_NOTE};
use serat_core::{IndexError, TypeSpec, Violation};

use crate::Reader;
#[cfg(test)]
use crate::registry::pause;
use crate::registry::{self, Assessed, Found, cut};
use crate::schema::sqlite;

/// Warnings returned for one note; [`NoteCheck::total`] counts the rest.
pub const MAX_WARNINGS: usize = 200;
/// Bytes of the warnings of one note: each warning's strings, a value as cut, plus 64.
/// The list stops before the first warning that does not fit.
pub const MAX_WARNING_BYTES: usize = 256 * 1024;
/// Characters of a value in a warning.
pub const MAX_VALUE_CHARS: usize = 256;
/// Problems returned for one type note.
pub const MAX_PROBLEMS: usize = 200;
/// Characters of one problem.
pub const MAX_PROBLEM_CHARS: usize = 500;
/// Bytes of one [`TypeList`]: the UTF-8 bytes of names, values and defaults, plus 64
/// for each type and each field and 8 for each value and each default item, so that
/// empty strings are bounded too.
pub const MAX_REGISTRY_BYTES: usize = 256 * 1024;
const ITEM_COST: usize = 64;
const VALUE_COST: usize = 8;
/// A stored declaration (`spec_json`), its escapes undone, is never longer than this
/// times what it counts against [`MAX_REGISTRY_BYTES`]. The worst is a field, 88 bytes
/// of JSON around its name for the 64 it counts.
const JSON_PER_COUNTED_BYTE: usize = 2;

/// The row of a note the index has read: an online-only file (`local = 0`) and one the
/// disk refused (`hash = ''`) have a row but have not been read, and neither has one the
/// writer could only store by name (`hash` of 64 zeros, rule 2 of #423).
const NOTE: &str = "SELECT id, hash, type FROM notes
      WHERE path = ?1 AND kind = 'note' AND local = 1 AND hash <> ''
        AND hash <> '0000000000000000000000000000000000000000000000000000000000000000'";
/// A type note's own row.
const TYPE_NOTE_ROW: &str = "SELECT name, problems_json, spec_json IS NOT NULL AND active = 0
       FROM types WHERE note_id = ?1";
/// Every declaration in force, by name in byte order.
const DECLARATIONS: &str = "SELECT name, spec_json FROM types WHERE active = 1 ORDER BY name";

/// Every statement of the two reads, by name, for the plan check.
pub const STATEMENTS: [(&str, &str); 8] = [
    ("note_check note", NOTE),
    ("note_check spec", registry::SPEC),
    ("note_check names", registry::ACTIVE_NAMES),
    ("note_check stale", registry::STALE),
    ("note_check values", registry::NOTE_VALUES),
    ("note_check refused", registry::REFUSED),
    ("note_check type note", TYPE_NOTE_ROW),
    ("type_registry", DECLARATIONS),
];

/// Whether, and against what, a note was checked. **No warnings means "nothing found"
/// only for [`TypeCheck::Checked`]**, and never that the note is valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeCheck {
    /// No `type`, or no declaration of that name in force. The warnings can hold one
    /// [`Violation::TypeCase`].
    Undeclared,
    /// Checked against the declaration in force, as far as the index could read both.
    /// Three things give no warning of their own yet: a frontmatter value the parser
    /// refuses (its key counts as absent), a frontmatter value read in part, such as one
    /// that continues on the next line or a block text (only what is on the key's own
    /// line is checked), and a field the type note declares wrongly (it is not checked,
    /// and only the type note says so).
    Checked,
    /// The type's notes are being re-coerced: no warnings, and that says nothing.
    Updating,
    /// A type note, which is not checked against a type.
    TypeNote {
        /// What [`Reader::type_notes`] would say of it, capped. Empty when it is good.
        problems: Vec<String>,
    },
}

/// What the index knows against one note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteCheck {
    /// The note's hash as indexed, lowercase hex.
    pub hash: String,
    /// The note's `type` as indexed.
    pub type_name: Option<String>,
    /// Whether the note was checked.
    pub check: TypeCheck,
    /// In declared field order; at most [`MAX_WARNINGS`] and [`MAX_WARNING_BYTES`],
    /// values cut to [`MAX_VALUE_CHARS`]. Can be empty while `total` is not 0.
    pub warnings: Vec<Violation>,
    /// How many there are.
    pub total: u32,
}

/// The declarations in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeList {
    /// By name in byte order, each with its fields in the order of its type note.
    pub types: Vec<TypeSpec>,
    /// At least one type was left out because it did not fit in what was left of
    /// [`MAX_REGISTRY_BYTES`].
    pub truncated: bool,
}

/// How many bytes longer `json` is for its escapes: five for each `\uXXXX`, one for
/// each other.
fn escape_bytes(json: &str) -> usize {
    let mut bytes = json.bytes();
    let mut extra = 0;
    while let Some(byte) = bytes.next() {
        if byte == b'\\' {
            extra += if bytes.next() == Some(b'u') { 5 } else { 1 };
        }
    }
    extra
}

/// Whether the declaration stored as `json` certainly counts more than `left`, told
/// without parsing it. Never true of one that fits.
fn cannot_fit(json: &str, left: usize) -> bool {
    let most = JSON_PER_COUNTED_BYTE * left;
    // The escapes are looked for only in a declaration long enough to matter.
    json.len() > most && json.len().saturating_sub(escape_bytes(json)) > most
}

/// What one declaration counts against [`MAX_REGISTRY_BYTES`].
fn cost(spec: &TypeSpec) -> usize {
    let strings = |list: &Option<Vec<String>>| {
        list.iter()
            .flatten()
            .map(|item| VALUE_COST + item.len())
            .sum::<usize>()
    };
    let field = |f: &FieldSpec| ITEM_COST + f.name.len() + strings(&f.values) + strings(&f.default);
    ITEM_COST + spec.name.len() + spec.fields.iter().map(field).sum::<usize>()
}

impl Reader {
    /// The note at `path`, its type and what the type says is wrong with it, all from
    /// one read snapshot. `None` when the index has not read the note: it has no row,
    /// is stored online only, or is not a note.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says, or [`IndexError::Corrupt`] on an unreadable row.
    pub fn note_check(&self, path: &str) -> Result<Option<NoteCheck>, IndexError> {
        // Several statements: a save or a type change between two of them would pair
        // one version's warnings with another's hash or state.
        let tx = self.connection().unchecked_transaction().map_err(sqlite)?;
        let note: Option<(i64, String, Option<String>)> = tx
            .prepare_cached(NOTE)
            .map_err(sqlite)?
            .query_row([path], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()
            .map_err(sqlite)?;
        let Some((note_id, hash, type_name)) = note else {
            return Ok(None);
        };
        #[cfg(test)]
        pause::at(pause::Point::AfterNoteRead);
        let mut found = Found::new(MAX_WARNINGS, MAX_WARNING_BYTES, MAX_VALUE_CHARS);
        let check = match registry::assess(&tx, note_id, type_name.as_deref(), &mut found)? {
            Assessed::Undeclared => TypeCheck::Undeclared,
            Assessed::Checked => TypeCheck::Checked,
            Assessed::Updating => TypeCheck::Updating,
            Assessed::TypeNote => TypeCheck::TypeNote {
                problems: type_note_problems(&tx, note_id)?,
            },
        };
        Ok(Some(NoteCheck {
            hash,
            type_name,
            check,
            warnings: found.kept,
            total: u32::try_from(found.total).unwrap_or(u32::MAX),
        }))
    }

    /// The declarations in force (ADR-0021 decision 2), up to [`MAX_REGISTRY_BYTES`].
    /// Types are taken by name; one is listed whole or not at all. One that does not
    /// fit in what is left is skipped, and later ones that fit are still listed. One
    /// statement, so one snapshot.
    ///
    /// Rows are read until fewer than 64 bytes are left. A declaration that
    /// `cannot_fit` by its stored length is skipped unparsed, at the cost of reading it.
    /// Any other skipped one is parsed, to count it, and dropped; its JSON, escapes
    /// undone, is at most twice what was left.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says, or [`IndexError::Corrupt`] on an unreadable row.
    pub fn type_registry(&self) -> Result<TypeList, IndexError> {
        let mut stmt = self
            .connection()
            .prepare_cached(DECLARATIONS)
            .map_err(sqlite)?;
        let mut rows = stmt.query(params![]).map_err(sqlite)?;
        let mut list = TypeList {
            types: Vec::new(),
            truncated: false,
        };
        let mut left = MAX_REGISTRY_BYTES;
        while let Some(row) = rows.next().map_err(sqlite)? {
            // No type fits in this, and here is one that is therefore left out.
            if left < ITEM_COST {
                list.truncated = true;
                break;
            }
            let json = row
                .get_ref(1)
                .map_err(sqlite)?
                .as_str()
                .map_err(|e| sqlite(e.into()))?;
            if cannot_fit(json, left) {
                list.truncated = true;
                continue;
            }
            let spec: TypeSpec = serde_json::from_str(json).map_err(registry::json_error)?;
            match left.checked_sub(cost(&spec)) {
                Some(rest) => {
                    left = rest;
                    list.types.push(spec);
                }
                None => list.truncated = true,
            }
        }
        Ok(list)
    }
}

/// The problems of the type note `note_id`, in the words and order of
/// [`Reader::type_notes`]. The one that says why the whole note is not in force comes
/// last there, so a place is kept for it under the cap.
fn type_note_problems(
    conn: &rusqlite::Connection,
    note_id: i64,
) -> Result<Vec<String>, IndexError> {
    let row: Option<(String, String, bool)> = conn
        .prepare_cached(TYPE_NOTE_ROW)
        .map_err(sqlite)?
        .query_row([note_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(sqlite)?;
    let Some((name, stored, shadowed)) = row else {
        return Err(IndexError::Corrupt {
            message: format!("note {note_id} has `type: {TYPE_NOTE}` and no `types` row"),
        });
    };
    let mut problems = registry::problem_texts(&stored)?;
    let derived = registry::derived_problem(&name, shadowed);
    problems.truncate(MAX_PROBLEMS - usize::from(derived.is_some()));
    problems.extend(derived);
    Ok(problems
        .iter()
        .map(|problem| cut(problem, MAX_PROBLEM_CHARS).to_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serat_core::schema::{RawEntry, RawTypeNote, RawValue, declare};
    use serat_core::{
        ByteRange, ContentHash, Field, FieldOwner, FieldSource, FieldValue, IndexOp, IndexWriter,
        NoteKind, NoteMeta, ParsedNote, ScalarKind, VaultPath,
    };

    use super::*;
    use crate::writer::{ActorOptions, IndexActor};

    fn path(path: &str) -> VaultPath {
        VaultPath::new(path).expect("path")
    }

    fn upsert(at: &str, hash: u8, parsed: ParsedNote) -> IndexOp {
        IndexOp::UpsertNote {
            meta: NoteMeta {
                path: path(at),
                kind: NoteKind::Note,
                size: 1,
                mtime_ms: 0,
                hash: ContentHash::from_bytes([hash; 32]),
            },
            parsed: Box::new(parsed),
            unread: None,
        }
    }

    /// A value starting with `*` is a list of the comma-separated rest.
    fn entry(keys: &[(&str, &str)]) -> RawEntry {
        RawEntry {
            keys: keys
                .iter()
                .map(|&(k, v)| {
                    let value = match v.strip_prefix('*') {
                        Some(items) => {
                            RawValue::List(items.split(',').map(str::to_owned).collect())
                        }
                        None => RawValue::Scalar(v.to_owned()),
                    };
                    (k.to_owned(), value)
                })
                .collect(),
            broken: false,
        }
    }

    fn type_note(at: &str, name: &str, entries: Vec<RawEntry>) -> IndexOp {
        let raw = RawTypeNote {
            name: Some(name.to_owned()),
            fields: Some(entries),
        };
        upsert(
            at,
            9,
            ParsedNote {
                note_type: Some(TYPE_NOTE.to_owned()),
                declaration: Some(Box::new(declare(&raw, "stem"))),
                ..ParsedNote::default()
            },
        )
    }

    /// A note of `note_type` with one frontmatter row per `(key, literal)`.
    fn note(at: &str, hash: u8, note_type: Option<&str>, values: &[(&str, &str)]) -> IndexOp {
        let fields = values
            .iter()
            .map(|&(key, value)| Field {
                key: key.to_owned(),
                value: FieldValue::Text(value.to_owned()),
                literals: vec![value.to_owned()],
                source: FieldSource::Frontmatter,
                range: ByteRange::new(0, 1),
                value_range: ByteRange::new(0, 1),
                block_ord: None,
                owner: FieldOwner::Note,
            })
            .collect();
        upsert(
            at,
            hash,
            ParsedNote {
                note_type: note_type.map(str::to_owned),
                fields,
                ..ParsedNote::default()
            },
        )
    }

    struct Fixture {
        actor: IndexActor,
        db: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(ops: impl IntoIterator<Item = IndexOp>) -> Self {
            let dir = tempfile::tempdir().expect("dir");
            let db = dir.path().join("index.db");
            let conn = crate::schema::open(&db).expect("open");
            crate::schema::bootstrap_if_empty(&conn).expect("bootstrap");
            let actor = IndexActor::with_options(conn, ActorOptions::default());
            let fixture = Self {
                actor,
                db,
                _dir: dir,
            };
            fixture.send(ops);
            fixture
        }

        fn send(&self, ops: impl IntoIterator<Item = IndexOp>) {
            let writer = self.actor.handle();
            for op in ops {
                writer.submit(op).expect("submit");
            }
            writer.flush().expect("flush");
        }

        fn reader(&self) -> Reader {
            Reader::open(&self.db).expect("reader")
        }

        fn check(&self, at: &str) -> Option<NoteCheck> {
            self.reader().note_check(at).expect("check")
        }

        fn read(&self, at: &str) -> NoteCheck {
            self.check(at).expect("read by the index")
        }
    }

    fn missing(field: &str) -> Violation {
        Violation::Missing {
            field: field.to_owned(),
        }
    }

    /// #379: a refusal's row goes when the note is fixed or deleted, and follows a
    /// rename.
    #[test]
    fn a_refused_key_is_forgotten_with_its_note_and_moves_with_it() {
        let broken = |at: &str, hash| {
            upsert(
                at,
                hash,
                ParsedNote {
                    refused: vec![serat_core::RefusedValue::new(
                        "due",
                        serat_core::RefusalReason::Continued,
                        true,
                    )],
                    ..ParsedNote::default()
                },
            )
        };
        let f = Fixture::new([broken("a.md", 1), broken("b.md", 2), broken("c.md", 3)]);
        f.send([
            note("a.md", 4, None, &[("due", "1")]),
            IndexOp::Rename {
                from: path("b.md"),
                to: path("d.md"),
            },
            IndexOp::Remove { path: path("c.md") },
        ]);
        let rows: Vec<String> = f
            .reader()
            .connection()
            .prepare("SELECT n.path FROM fields_refused r LEFT JOIN notes n ON n.id = r.note_id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(rows, ["d.md"]);
    }

    fn project(at: &str) -> IndexOp {
        type_note(
            at,
            "project",
            vec![
                entry(&[("name", "zeta"), ("required", "true")]),
                entry(&[("name", "due"), ("type", "date")]),
                entry(&[("name", "status"), ("values", "*active,done")]),
                entry(&[("name", "alpha"), ("required", "true")]),
            ],
        )
    }

    #[test]
    fn a_checked_note_lists_every_kind_of_warning_in_declared_order() {
        let f = Fixture::new([
            project("t.md"),
            note(
                "n.md",
                1,
                Some("project"),
                &[
                    // Written in another order than declared.
                    ("status", "later"),
                    ("status", "done"),
                    ("due", "soon"),
                    ("undeclared", "x"),
                ],
            ),
            note(
                "ok.md",
                2,
                Some("project"),
                &[("zeta", "1"), ("alpha", "2"), ("due", "2026-01-09")],
            ),
        ]);
        let found = f.read("n.md");
        assert_eq!(found.check, TypeCheck::Checked);
        assert_eq!(found.type_name.as_deref(), Some("project"));
        assert_eq!(found.hash, "01".repeat(32));
        assert_eq!(
            found.warnings,
            [
                missing("zeta"),
                Violation::NotCoercible {
                    field: "due".to_owned(),
                    value: "soon".to_owned(),
                    expected: ScalarKind::Date,
                },
                Violation::SeveralValues {
                    field: "status".to_owned(),
                    count: 2,
                },
                Violation::NotInValues {
                    field: "status".to_owned(),
                    value: "later".to_owned(),
                },
                missing("alpha"),
            ]
        );
        assert_eq!(found.total, 5);
        // The uncapped read says the same.
        assert_eq!(f.reader().violations("n.md").expect("all"), found.warnings);
        let good = f.read("ok.md");
        assert_eq!(
            (good.check, good.warnings, good.total),
            (TypeCheck::Checked, Vec::new(), 0)
        );
    }

    #[test]
    fn a_note_with_no_declaration_in_force_is_undeclared() {
        let f = Fixture::new([
            project("t.md"),
            note("none.md", 1, None, &[("due", "soon")]),
            note("other.md", 2, Some("person"), &[("due", "soon")]),
            note("case.md", 3, Some("Project"), &[]),
        ]);
        for (at, type_name) in [("none.md", None), ("other.md", Some("person"))] {
            let found = f.read(at);
            assert_eq!(found.check, TypeCheck::Undeclared, "{at}");
            assert_eq!(found.type_name.as_deref(), type_name);
            assert_eq!((found.warnings, found.total), (Vec::new(), 0));
        }
        let case = f.read("case.md");
        assert_eq!(case.check, TypeCheck::Undeclared);
        assert_eq!(
            case.warnings,
            [Violation::TypeCase {
                written: "Project".to_owned(),
                declared: "project".to_owned(),
            }]
        );
        assert_eq!(case.total, 1);
    }

    #[test]
    fn a_type_being_recoerced_is_updating_and_not_checked() {
        let f = Fixture::new([
            project("t.md"),
            note("n.md", 1, Some("project"), &[("due", "soon")]),
        ]);
        // The writer stops before the first re-coercion step, so the mark stays.
        f.actor.fault_injector().stop_recoercion_after(0);
        f.send([type_note(
            "t.md",
            "project",
            vec![entry(&[("name", "due"), ("type", "number")])],
        )]);
        let found = f.read("n.md");
        assert_eq!(found.check, TypeCheck::Updating);
        assert_eq!((found.warnings, found.total), (Vec::new(), 0));
        assert_eq!(found.type_name.as_deref(), Some("project"));
        // The declaration itself is listed at once.
        let list = f.reader().type_registry().expect("registry");
        assert_eq!(list.types[0].fields[0].kind, ScalarKind::Number);
    }

    #[test]
    fn a_type_note_reports_its_own_problems_and_is_not_checked() {
        let f = Fixture::new([
            type_note(
                "a.md",
                "project",
                vec![entry(&[("name", "due"), ("type", "link")])],
            ),
            type_note("b.md", "project", vec![entry(&[("name", "due")])]),
            type_note("c.md", "person", Vec::new()),
            type_note("d.md", TYPE_NOTE, Vec::new()),
            // Would give every type note a `type_case` if they were checked.
            type_note("e.md", "Type", Vec::new()),
        ]);
        let problems = |at: &str| {
            let found = f.read(at);
            assert_eq!(found.type_name.as_deref(), Some(TYPE_NOTE));
            assert_eq!((found.warnings, found.total), (Vec::new(), 0), "{at}");
            match found.check {
                TypeCheck::TypeNote { problems } => problems,
                other => panic!("{at}: {other:?}"),
            }
        };
        let words = f.reader().type_notes().expect("types");
        for note in &words {
            assert_eq!(problems(&note.path), note.problems, "{}", note.path);
        }
        assert_eq!(problems("a.md").len(), 1, "a refused entry");
        assert_eq!(
            problems("b.md"),
            ["another type note with a lower path declares `project`"]
        );
        assert_eq!(problems("c.md"), Vec::<String>::new());
        assert_eq!(problems("d.md"), ["the name `type` is reserved"]);
    }

    #[test]
    fn a_note_the_index_has_not_read_has_no_answer() {
        let f = Fixture::new([
            project("t.md"),
            note("n.md", 1, Some("project"), &[]),
            IndexOp::UpsertNotLocal {
                path: path("cloud.md"),
                kind: NoteKind::Note,
                size: 1,
                mtime_ms: 0,
            },
            IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: path("a.pdf"),
                    kind: NoteKind::Asset,
                    size: 1,
                    mtime_ms: 0,
                    hash: ContentHash::from_bytes([4; 32]),
                },
            },
        ]);
        assert_eq!(f.check("new.md"), None);
        assert_eq!(f.check("cloud.md"), None, "online only");
        assert_eq!(f.check("a.pdf"), None, "not a note");
        assert!(f.check("n.md").is_some());
        f.send([IndexOp::Remove { path: path("n.md") }]);
        assert_eq!(f.check("n.md"), None, "deleted");
    }

    #[test]
    fn a_save_during_the_read_does_not_reach_it() {
        let f = Fixture::new([
            project("t.md"),
            note("n.md", 1, Some("project"), &[("zeta", "1")]),
        ]);
        let writer = f.actor.handle();
        pause::arm(pause::Point::AfterNoteRead, move || {
            writer
                .submit(note("n.md", 2, Some("project"), &[("alpha", "2")]))
                .expect("submit");
            writer.flush().expect("flush");
        });
        let found = f.read("n.md");
        assert!(!pause::armed(), "the save ran during the read");
        assert_eq!(found.hash, "01".repeat(32));
        assert_eq!(found.warnings, [missing("alpha")]);
        assert_eq!(f.read("n.md").warnings, [missing("zeta")]);
    }

    #[test]
    fn a_type_change_during_the_read_does_not_reach_it() {
        for point in [pause::Point::AfterNoteRead, pause::Point::AfterStaleCheck] {
            let f = Fixture::new([
                project("t.md"),
                note("n.md", 1, Some("project"), &[("due", "soon")]),
            ]);
            let writer = f.actor.handle();
            pause::arm(point, move || {
                // `due` becomes text, which `soon` is; the writer re-coerces.
                writer
                    .submit(type_note(
                        "t.md",
                        "project",
                        vec![entry(&[("name", "due"), ("required", "true")])],
                    ))
                    .expect("submit");
                writer.flush().expect("flush");
            });
            let found = f.read("n.md");
            assert!(!pause::armed(), "the change ran during the read");
            assert_eq!(found.check, TypeCheck::Checked, "{point:?}");
            assert_eq!(
                found.warnings,
                [
                    missing("zeta"),
                    Violation::NotCoercible {
                        field: "due".to_owned(),
                        value: "soon".to_owned(),
                        expected: ScalarKind::Date,
                    },
                    missing("alpha"),
                ],
                "{point:?}"
            );
            assert_eq!(f.read("n.md").warnings, []);
        }
    }

    #[test]
    fn warnings_past_the_cap_are_counted_and_long_values_are_cut() {
        // Two bytes a character: a cut by bytes would be half as long, or split one.
        let long = "é".repeat(100_000);
        let mut entries: Vec<RawEntry> = (0..300)
            .map(|i| entry(&[("name", &format!("f{i:03}")), ("required", "true")]))
            .collect();
        entries.insert(
            0,
            entry(&[("name", "list"), ("type", "list"), ("items", "number")]),
        );
        entries.insert(1, entry(&[("name", "status"), ("values", "*a,b")]));
        let mut values: Vec<(&str, &str)> = vec![("list", "1"), ("list", &long)];
        values.extend(std::iter::repeat_n(("list", "x"), 500));
        values.push(("status", &long));
        let f = Fixture::new([
            type_note("t.md", "p", entries),
            note("n.md", 1, Some("p"), &values),
        ]);
        let found = f.read("n.md");
        assert_eq!(found.warnings.len(), MAX_WARNINGS);
        // 501 bad items, one bad status, 300 missing.
        assert_eq!(found.total, 802);
        let Violation::NotCoercible { value, .. } = &found.warnings[0] else {
            panic!("{:?}", found.warnings[0]);
        };
        assert_eq!(*value, "é".repeat(MAX_VALUE_CHARS));
        assert!(
            found.warnings[1..]
                .iter()
                .all(|w| matches!(w, Violation::NotCoercible { value, .. } if value == "x"))
        );
        assert_eq!(f.reader().violations("n.md").expect("all").len(), 802);
    }

    #[test]
    fn a_long_value_is_compared_whole_and_cut_after() {
        // Allowed values that share their first 256 characters.
        let head = "v".repeat(MAX_VALUE_CHARS);
        let (allowed, other) = (format!("{head}a"), format!("{head}b"));
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![entry(&[("name", "k"), ("values", &format!("*{allowed}"))])],
            ),
            note("ok.md", 1, Some("p"), &[("k", &allowed)]),
            note("no.md", 2, Some("p"), &[("k", &other)]),
        ]);
        assert_eq!(f.read("ok.md").warnings, []);
        assert_eq!(
            f.read("no.md").warnings,
            [Violation::NotInValues {
                field: "k".to_owned(),
                value: head,
            }]
        );
    }

    #[test]
    fn a_huge_enumeration_against_a_long_list_is_answered() {
        let values: Vec<String> = (0..20_000).map(|i| format!("v{i}")).collect();
        let listed = format!("*{}", values.join(","));
        let items: Vec<(&str, &str)> = values.iter().map(|v| ("k", v.as_str())).collect();
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![entry(&[
                    ("name", "k"),
                    ("type", "list"),
                    ("values", &listed),
                ])],
            ),
            note("n.md", 1, Some("p"), &items),
        ]);
        assert_eq!(f.read("n.md").total, 0);
    }

    #[test]
    fn a_type_note_with_very_many_long_problems_is_capped_and_keeps_why_it_is_not_in_force() {
        // Each refused entry names its kind, so each problem is long.
        let bad = |i: usize| {
            entry(&[
                ("name", "a"),
                ("type", &format!("{i}{}", "é".repeat(2_000))),
            ])
        };
        let f = Fixture::new([
            type_note("a.md", "p", Vec::new()),
            type_note("b.md", "p", (0..1_000).map(bad).collect()),
        ]);
        let TypeCheck::TypeNote { problems } = f.read("b.md").check else {
            panic!("a type note");
        };
        assert_eq!(problems.len(), MAX_PROBLEMS);
        assert!(
            problems
                .iter()
                .all(|p| p.chars().count() <= MAX_PROBLEM_CHARS)
        );
        assert_eq!(problems[0].chars().count(), MAX_PROBLEM_CHARS);
        assert_eq!(
            problems[MAX_PROBLEMS - 1],
            "another type note with a lower path declares `p`"
        );
    }

    #[test]
    fn the_registry_lists_what_is_in_force_by_name_with_fields_as_declared() {
        let f = Fixture::new([
            project("t.md"),
            type_note("u.md", "Zebra", Vec::new()),
            type_note(
                "v.md",
                "apple",
                vec![entry(&[
                    ("name", "tags"),
                    ("type", "list"),
                    ("items", "number"),
                    ("values", "*2,1"),
                    ("default", "*1"),
                ])],
            ),
            // Shadowed, reserved and unusable: none is listed.
            type_note("z.md", "apple", Vec::new()),
            type_note("w.md", TYPE_NOTE, Vec::new()),
            upsert(
                "x.md",
                1,
                ParsedNote {
                    note_type: Some(TYPE_NOTE.to_owned()),
                    declaration: Some(Box::new(declare(&RawTypeNote::default(), "x"))),
                    ..ParsedNote::default()
                },
            ),
        ]);
        let list = f.reader().type_registry().expect("registry");
        assert!(!list.truncated);
        let names: Vec<&str> = list.types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Zebra", "apple", "project"], "byte order");
        let tags = &list.types[1].fields[0];
        assert!(tags.list && !tags.required);
        assert_eq!(tags.kind, ScalarKind::Number);
        assert_eq!(tags.values, Some(vec!["2".to_owned(), "1".to_owned()]));
        assert_eq!(tags.default, Some(vec!["1".to_owned()]));
        let fields: Vec<&str> = list.types[2]
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(fields, ["zeta", "due", "status", "alpha"]);
    }

    #[test]
    fn the_registry_leaves_out_whole_types_that_do_not_fit() {
        // A type whose name, field names, values and default come to `bytes`.
        let sized = |name: &str, bytes: usize| {
            // A type, two fields (`k` and `q`) and three values. What the value and its
            // copy in `default` leave is at most one byte, which the third value takes.
            let rest = bytes - name.len() - 2 - 3 * ITEM_COST - 3 * VALUE_COST;
            let value = "v".repeat(rest / 2);
            let pad = "p".repeat(rest % 2);
            let listed = format!("*{value}");
            type_note(
                &format!("{name}.md"),
                name,
                vec![
                    entry(&[("name", "k"), ("values", &listed), ("default", &value)]),
                    entry(&[("name", "q"), ("values", &format!("*{pad}"))]),
                ],
            )
        };
        let listed = |ops: Vec<IndexOp>| {
            let list = Fixture::new(ops)
                .reader()
                .type_registry()
                .expect("registry");
            let names: Vec<String> = list.types.into_iter().map(|t| t.name).collect();
            (names, list.truncated)
        };
        let half = MAX_REGISTRY_BYTES / 2;
        assert_eq!(
            listed(vec![sized("a", half), sized("b", half)]),
            (vec!["a".to_owned(), "b".to_owned()], false),
            "exactly the cap"
        );
        // `b` no longer fits; the smaller `c` still does.
        let small = |name: &str| type_note(&format!("{name}.md"), name, Vec::new());
        assert_eq!(
            listed(vec![sized("a", half), sized("b", half + 1), small("c")]),
            (vec!["a".to_owned(), "c".to_owned()], true),
            "one byte over"
        );
        assert_eq!(
            listed(vec![
                sized("a", MAX_REGISTRY_BYTES + 1),
                small("c"),
                small("d")
            ]),
            (vec!["c".to_owned(), "d".to_owned()], true),
            "one type over the cap by itself, first"
        );
        // Nothing is left: the read ends, and says so only if a type was left unread.
        assert_eq!(
            listed(vec![sized("a", MAX_REGISTRY_BYTES), small("c")]),
            (vec!["a".to_owned()], true),
            "full, with one unread"
        );
        assert_eq!(
            listed(vec![sized("a", MAX_REGISTRY_BYTES)]),
            (vec!["a".to_owned()], false),
            "full, with none unread"
        );
    }

    #[test]
    fn empty_strings_and_fields_are_not_free() {
        // Nothing but empty strings: 40,000 values at 8 each.
        let empty = format!("*{}", ",".repeat(39_999));
        let f = Fixture::new([type_note(
            "t.md",
            "p",
            vec![entry(&[("name", "k"), ("values", &empty)])],
        )]);
        let list = f.reader().type_registry().expect("registry");
        assert_eq!((list.types.len(), list.truncated), (0, true));
        // 4,100 short fields at 64 each.
        let fields = (0..4_100)
            .map(|i| entry(&[("name", &format!("f{i}"))]))
            .collect();
        let f = Fixture::new([type_note("t.md", "p", fields)]);
        let list = f.reader().type_registry().expect("registry");
        assert_eq!((list.types.len(), list.truncated), (0, true));
    }

    #[test]
    fn a_declaration_that_json_writes_long_is_still_listed() {
        // Six bytes of JSON for each byte counted, and just under the cap.
        let value = format!("*{}", "\u{1}".repeat(MAX_REGISTRY_BYTES - 200));
        let f = Fixture::new([type_note(
            "t.md",
            "p",
            vec![entry(&[("name", "k"), ("values", &value)])],
        )]);
        let list = f.reader().type_registry().expect("registry");
        assert_eq!((list.types.len(), list.truncated), (1, false));
    }

    #[test]
    fn a_declaration_too_long_to_fit_is_not_parsed() {
        let f = Fixture::new([
            type_note("a.md", "a", Vec::new()),
            type_note("b.md", "b", Vec::new()),
            type_note("c.md", "c", Vec::new()),
        ]);
        // Not JSON: parsing it would be an error.
        crate::schema::open(&f.db)
            .expect("open")
            .execute(
                "UPDATE types SET spec_json = printf('%.*c', ?1, 'x') WHERE name = 'b'",
                [(JSON_PER_COUNTED_BYTE * MAX_REGISTRY_BYTES + 1) as i64],
            )
            .expect("update");
        let list = f.reader().type_registry().expect("registry");
        let names: Vec<&str> = list.types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!((names, list.truncated), (vec!["a", "c"], true));
    }

    #[test]
    fn a_declaration_of_many_small_fields_that_fits_is_still_listed() {
        // The most JSON for each byte counted without escapes.
        let fields = (0..3_800)
            .map(|i| entry(&[("name", &format!("{i:x}")), ("type", "boolean")]))
            .collect();
        let f = Fixture::new([type_note("t.md", "p", fields)]);
        let list = f.reader().type_registry().expect("registry");
        assert_eq!((list.types.len(), list.truncated), (1, false));
    }

    #[test]
    fn a_scalar_field_with_more_bad_values_than_the_cap_leaves_the_next_field_counted() {
        let values: Vec<(&str, &str)> = std::iter::repeat_n(("a", "x"), 300)
            .chain([("b", "y")])
            .collect();
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![
                    entry(&[("name", "a"), ("type", "number")]),
                    entry(&[("name", "b"), ("type", "number")]),
                ],
            ),
            note("n.md", 1, Some("p"), &values),
        ]);
        let found = f.read("n.md");
        assert_eq!(found.warnings.len(), MAX_WARNINGS);
        assert!(matches!(
            found.warnings[0],
            Violation::SeveralValues { count: 300, .. }
        ));
        assert!(
            found.warnings[1..]
                .iter()
                .all(|w| matches!(w, Violation::NotCoercible { field, .. } if field == "a"))
        );
        // One `SeveralValues`, 300 bad `a` and one bad `b`.
        assert_eq!(found.total, 302);
    }

    /// A list of numbers with a name of `len` letters, then a required `z`, and a note
    /// with `bad` items in the list.
    fn long_named(len: usize, bad: &[&str]) -> (String, Fixture) {
        let name = "n".repeat(len);
        let values: Vec<(&str, &str)> = bad.iter().map(|v| (name.as_str(), *v)).collect();
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![
                    entry(&[("name", &name), ("type", "list"), ("items", "number")]),
                    entry(&[("name", "z"), ("required", "true")]),
                ],
            ),
            note("n.md", 1, Some("p"), &values),
        ]);
        (name, f)
    }

    #[test]
    fn warnings_stop_at_the_byte_limit_with_whole_names_and_an_exact_total() {
        let (name, f) = long_named(10_000, &["x"; 200]);
        let found = f.read("n.md");
        let each = 64 + name.len() + 1;
        let fit = MAX_WARNING_BYTES / each;
        assert_eq!(found.warnings.len(), fit);
        assert!(
            found
                .warnings
                .iter()
                .all(|w| matches!(w, Violation::NotCoercible { field, .. } if *field == name))
        );
        // 200 bad items and `z` missing, which is small enough for what is left but
        // comes after one that did not fit.
        assert!(MAX_WARNING_BYTES - fit * each > 65);
        assert_eq!(found.total, 201);
        assert_eq!(f.reader().violations("n.md").expect("all").len(), 201);
    }

    #[test]
    fn a_shorter_value_after_one_that_did_not_fit_is_not_returned() {
        // Room for one warning with a short value, then for another with a short value
        // but not for one with a long value.
        let long = "\u{1F600}".repeat(MAX_VALUE_CHARS);
        let (_, f) = long_named(130_800, &["x", &long, "y"]);
        let found = f.read("n.md");
        assert_eq!(found.warnings.len(), 1);
        assert!(
            matches!(&found.warnings[0], Violation::NotCoercible { value, .. } if value == "x")
        );
        assert_eq!(found.total, 4);
    }

    #[test]
    fn a_name_over_the_byte_limit_leaves_the_list_empty() {
        let name = "n".repeat(MAX_WARNING_BYTES);
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![
                    entry(&[("name", &name), ("required", "true")]),
                    entry(&[("name", "z"), ("required", "true")]),
                ],
            ),
            note("n.md", 1, Some("p"), &[]),
        ]);
        let found = f.read("n.md");
        assert_eq!(found.check, TypeCheck::Checked);
        assert_eq!((found.warnings, found.total), (Vec::new(), 2));
    }

    #[test]
    fn a_value_is_cut_by_unicode_scalar_values() {
        // Four bytes and two UTF-16 units each.
        let value = "\u{1D11E}".repeat(1_000);
        let f = Fixture::new([
            type_note(
                "t.md",
                "p",
                vec![entry(&[("name", "k"), ("type", "number")])],
            ),
            note("n.md", 1, Some("p"), &[("k", &value)]),
        ]);
        let found = f.read("n.md");
        let Violation::NotCoercible { value, .. } = &found.warnings[0] else {
            panic!("{:?}", found.warnings);
        };
        assert_eq!(*value, "\u{1D11E}".repeat(MAX_VALUE_CHARS));
    }
}
