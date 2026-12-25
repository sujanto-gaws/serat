//! The schema registry end to end: real files, the real parser, incremental upserts
//! against a full rebuild of the same files (FR-STR-01, FR-STR-02; ADR-0021 and
//! Amendment 1; TC-030, TC-032).

use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use serat_core::{IndexOp, IndexWriter, SchemaProvider, VaultPath, Violation};
use serat_index::{IndexHandle, Reader, Staleness, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;

struct Work {
    root: PathBuf,
    handle: Option<IndexHandle>,
}

impl Work {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("budget-types-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("vault/types")).expect("mkdir");
        let handle = IndexHandle::open(&root.join("index")).expect("open");
        Self {
            root,
            handle: Some(handle),
        }
    }

    fn handle(&self) -> &IndexHandle {
        self.handle.as_ref().expect("open")
    }

    fn vault(&self) -> PathBuf {
        self.root.join("vault")
    }

    /// Write (or delete, on `None`) a file and index it, as a save does.
    fn save(&self, path: &str, content: Option<&str>) {
        let file = self.vault().join(path);
        match content {
            Some(content) => std::fs::write(&file, content).expect("write"),
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
        let vault = serat_vault::Vault::open(self.vault()).expect("vault");
        let path = VaultPath::new(path).expect("path");
        self.handle()
            .apply(&vault, &CommonMarkParser, &vault, &path)
            .expect("apply");
        self.handle().writer().flush().expect("flush");
    }

    fn rename(&self, from: &str, to: &str) {
        std::fs::rename(self.vault().join(from), self.vault().join(to)).expect("rename");
        let writer = self.handle().writer();
        writer
            .submit(IndexOp::Rename {
                from: VaultPath::new(from).expect("from"),
                to: VaultPath::new(to).expect("to"),
            })
            .expect("submit");
        writer.flush().expect("flush");
    }

    fn reader(&self) -> Reader {
        Reader::open(&index_path(&self.root.join("index"))).expect("reader")
    }

    fn violations(&self, path: &str) -> Vec<Violation> {
        self.reader().violations(path).expect("violations")
    }

    /// The incremental index equals a rebuild of the same files.
    fn assert_equals_rebuild(&self, context: &str) {
        let fresh = self.root.join("fresh");
        let vault = serat_vault::Vault::open(self.vault()).expect("vault");
        rebuild(&vault, &CommonMarkParser, &self.vault(), &fresh).expect("rebuild");
        assert_eq!(
            snapshot(&self.root.join("index")),
            snapshot(&fresh),
            "{context}"
        );
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.handle = None;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn snapshot(index: &Path) -> Vec<Vec<Value>> {
    let conn = schema::open(&index_path(index)).expect("open");
    let mut out = Vec::new();
    for sql in [
        "SELECT n.path, t.name, t.name_src, t.spec_hash, t.problems_json, t.active
           FROM types t JOIN notes n ON n.id = t.note_id ORDER BY n.path",
        "SELECT n.path, f.key, f.val_text, f.lit_kind, f.val_num, f.val_date, f.val_bool,
                f.source, f.on_task
           FROM fields f JOIN notes n ON n.id = f.note_id ORDER BY n.path, f.id",
        "SELECT n.path, t.due, t.owner, t.est
           FROM tasks t JOIN notes n ON n.id = t.note_id ORDER BY n.path, t.byte_start",
    ] {
        let mut stmt = conn.prepare(sql).expect("prepare");
        let columns = stmt.column_count();
        let rows = stmt
            .query_map([], |row| {
                (0..columns).map(|i| row.get::<_, Value>(i)).collect()
            })
            .expect("query");
        out.extend(rows.map(|row| row.expect("row")));
    }
    out
}

/// A type note declaring `name` (the file's stem if `None`) with `(field, keys)`.
fn type_note(name: Option<&str>, fields: &[(&str, &str)]) -> String {
    let mut out = String::from("---\ntype: type\n");
    if let Some(name) = name {
        out.push_str(&format!("name: {name}\n"));
    }
    if fields.is_empty() {
        out.push_str("fields: []\n");
    } else {
        out.push_str("fields:\n");
        for (field, keys) in fields {
            out.push_str(&format!("  - name: {field}\n"));
            for key in keys.split(';').filter(|k| !k.is_empty()) {
                out.push_str(&format!("    {}\n", key.trim()));
            }
        }
    }
    out.push_str("---\n");
    out
}

fn typed(work: &Work, path: &str, key: &str) -> Vec<(Option<f64>, Option<String>, Option<i64>)> {
    let conn = schema::open(&index_path(&work.root.join("index"))).expect("open");
    let mut stmt = conn
        .prepare(
            "SELECT f.val_num, f.val_date, f.val_bool FROM fields f
               JOIN notes n ON n.id = f.note_id WHERE n.path = ?1 AND f.key = ?2 ORDER BY f.id",
        )
        .expect("prepare");
    stmt.query_map([path, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("query")
        .map(|r| r.expect("row"))
        .collect()
}

#[test]
fn a_type_edit_delete_and_rename_recoerce_the_notes_of_the_type() {
    let work = Work::new("edit");
    let text = Some((None, None, None));
    work.save("n.md", Some("---\ntype: project\nsize: \"42\"\n---\n"));
    let size = |work: &Work| typed(work, "n.md", "size").first().cloned();
    assert_eq!(size(&work), text, "a quoted value is text until declared");

    work.save(
        "types/Project.md",
        Some(&type_note(None, &[("size", "type: number")])),
    );
    assert_eq!(size(&work), Some((Some(42.0), None, None)));
    work.save("types/Project.md", Some(&type_note(None, &[])));
    assert_eq!(size(&work), text, "un-declared");
    work.save(
        "types/Project.md",
        Some(&type_note(None, &[("size", "type: number")])),
    );
    work.rename("types/Project.md", "types/Other.md");
    assert_eq!(size(&work), text, "the name came from the file");
    work.assert_equals_rebuild("renamed away");
    work.rename("types/Other.md", "types/project.md");
    assert_eq!(size(&work), Some((Some(42.0), None, None)));
    work.save("types/project.md", None);
    assert_eq!(size(&work), text, "deleted");
    work.assert_equals_rebuild("deleted");
}

#[test]
fn a_file_named_type_keeps_its_declaration_through_the_reserved_name() {
    let work = Work::new("reserved");
    work.save("n.md", Some("---\ntype: p\nk: \"1\"\n---\n"));
    work.save(
        "types/type.md",
        Some(&type_note(None, &[("k", "type: number")])),
    );
    let notes = work.reader().type_notes().expect("types");
    assert!(!notes[0].active);
    assert!(notes[0].problems[0].contains("reserved"), "{notes:?}");
    work.rename("types/type.md", "types/p.md");
    assert_eq!(typed(&work, "n.md", "k"), [(Some(1.0), None, None)]);
    work.assert_equals_rebuild("out of the reserved name");
    work.rename("types/p.md", "types/type.md");
    assert_eq!(typed(&work, "n.md", "k"), [(None, None, None)]);
    work.assert_equals_rebuild("back into it");
}

#[test]
fn the_lowest_path_declares_a_name_and_the_others_are_reported() {
    let work = Work::new("shadow");
    work.save("n.md", Some("---\ntype: p\nk: \"1\"\n---\n"));
    work.save(
        "types/b.md",
        Some(&type_note(Some("p"), &[("k", "type: number")])),
    );
    work.save("types/a.md", Some(&type_note(Some("p"), &[])));
    let notes = work.reader().type_notes().expect("types");
    assert_eq!(
        notes.iter().map(|n| n.active).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(notes[1].problems[0].contains("lower path"), "{notes:?}");
    assert_eq!(typed(&work, "n.md", "k"), [(None, None, None)]);
    work.save("types/a.md", None);
    assert_eq!(typed(&work, "n.md", "k"), [(Some(1.0), None, None)]);
    work.assert_equals_rebuild("the second takes over");
}

#[test]
fn violations_name_the_field_and_keep_the_text() {
    let work = Work::new("violations");
    work.save(
        "types/project.md",
        Some(&type_note(
            None,
            &[
                ("due", "type: date; required: true"),
                ("size", "type: number"),
                ("state", "values: [open, done]"),
                ("tags", "type: list; items: boolean"),
            ],
        )),
    );
    work.save(
        "n.md",
        Some("---\ntype: project\nsize: big\nstate: lost\ntags: [true, maybe]\n---\nsize:: 2\n"),
    );
    let field = |name: &str| name.to_owned();
    assert_eq!(
        work.violations("n.md"),
        [
            Violation::Missing {
                field: field("due")
            },
            Violation::SeveralValues {
                field: field("size"),
                count: 2
            },
            Violation::NotCoercible {
                field: field("size"),
                value: field("big"),
                expected: serat_core::ScalarKind::Number
            },
            Violation::NotInValues {
                field: field("state"),
                value: field("lost")
            },
            Violation::NotCoercible {
                field: field("tags"),
                value: field("maybe"),
                expected: serat_core::ScalarKind::Boolean
            },
        ]
    );
    work.save("m.md", Some("---\ntype: Project\n---\n"));
    assert_eq!(
        work.violations("m.md"),
        [Violation::TypeCase {
            written: field("Project"),
            declared: field("project")
        }]
    );
}

#[test]
fn a_required_field_only_on_a_task_line_is_reported_missing() {
    let work = Work::new("taskonly");
    work.save(
        "types/project.md",
        Some(&type_note(None, &[("due", "type: date; required: true")])),
    );
    work.save(
        "n.md",
        Some("---\ntype: project\n---\n- [ ] ship [due:: 2026-01-09]\n- [ ] x [due:: soon]\n"),
    );
    assert_eq!(
        work.violations("n.md"),
        [Violation::Missing {
            field: "due".to_owned()
        }]
    );
    work.assert_equals_rebuild("task fields are never coerced");
}

#[test]
fn a_query_on_a_stale_type_is_refused() {
    let work = Work::new("stale");
    for name in ["a", "b"] {
        work.save(
            &format!("types/{name}.md"),
            Some(&type_note(None, &[("k", "required: true")])),
        );
    }
    work.save("n.md", Some("---\ntype: a\n---\n"));
    let compiled = work.reader().types().expect("types");
    let consulted =
        |name: &str| vec![(name.to_owned(), compiled.spec_hash(name).map(str::to_owned))];
    let both = [consulted("a"), consulted("b")].concat();
    let conn = schema::open(&index_path(&work.root.join("index"))).expect("open");
    conn.execute("INSERT INTO types_stale (name) VALUES ('a')", [])
        .expect("mark");
    let check =
        |c: &[(String, Option<String>)], all| work.reader().check_types(c, all).expect("check");
    let updating = Staleness::Updating("a".to_owned());
    assert_eq!(check(&consulted("a"), false), updating);
    assert_eq!(check(&both, true), updating);
    assert_eq!(check(&consulted("b"), false), Staleness::Current);
    assert_eq!(work.violations("n.md"), [], "not shown while marked");
}

#[test]
fn a_declaration_that_changes_between_compile_and_execute_is_refused() {
    let work = Work::new("changed");
    work.save("types/a.md", Some(&type_note(None, &[("k", "")])));
    let compile = |work: &Work| {
        let types = work.reader().types().expect("types");
        ["a", "b"].map(|n| (n.to_owned(), types.spec_hash(n).map(str::to_owned)))
    };
    let check =
        |c: &[(String, Option<String>)], all| work.reader().check_types(c, all).expect("check");
    let before = compile(&work);
    assert_eq!(check(&before, false), Staleness::Current);
    work.save(
        "types/a.md",
        Some(&type_note(None, &[("k", "type: number")])),
    );
    assert_eq!(check(&before, false), Staleness::Changed("a".to_owned()));
    let recompiled = compile(&work);
    assert_eq!(check(&recompiled, false), Staleness::Current);
    // "Not declared" is a dependency too, and so is every type of an untyped source.
    work.save("types/b.md", Some(&type_note(None, &[])));
    assert_eq!(
        check(&recompiled, false),
        Staleness::Changed("b".to_owned())
    );
    assert_eq!(
        check(&recompiled[..1], true),
        Staleness::Changed("b".to_owned())
    );
}

/// Random declarations, redeclarations, deletions and renames over literals that the
/// kinds disagree about: after every step the index equals a rebuild (ADR-0021
/// Amendment 1 §3, un-declaring included).
#[test]
fn any_history_of_type_edits_equals_a_rebuild() {
    const LITERALS: [&str; 18] = [
        "1",
        "-2.5",
        "007",
        "nan",
        "inf",
        "1e999",
        "2026-01-09",
        "2026-02-30",
        "2026-01-09 10:00",
        "2026-01-09 and later",
        "2026-01-09T10:00:00+02:00",
        "true",
        "FALSE",
        "yes",
        "\"42\"",
        "'2026-01-01'",
        "\"true\"",
        "[1, \"2\", x]",
    ];
    const KINDS: [&str; 6] = [
        "type: text",
        "type: number",
        "type: date",
        "type: boolean",
        "type: list; items: number",
        "type: list; items: date",
    ];
    const TYPE_PATHS: [&str; 4] = ["types/a.md", "types/b.md", "types/p.md", "types/type.md"];
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut below = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let work = Work::new("history");
    for step in 0..150 {
        let type_path = TYPE_PATHS[below(TYPE_PATHS.len())];
        let exists = work.vault().join(type_path).exists();
        match below(8) {
            0..=2 => {
                // p.md and type.md are named by their file; the others by key.
                let name = ["types/a.md", "types/b.md"]
                    .contains(&type_path)
                    .then(|| ["p", "q"][below(2)]);
                let fields: Vec<(&str, &str)> = ["k0", "k1", "k2"]
                    .into_iter()
                    .filter(|_| below(3) > 0)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|k| (k, KINDS[below(KINDS.len())]))
                    .collect();
                work.save(type_path, Some(&type_note(name, &fields)));
            }
            3 if exists => work.save(type_path, None),
            4 if exists => {
                let to = TYPE_PATHS[below(TYPE_PATHS.len())];
                if !work.vault().join(to).exists() {
                    work.rename(type_path, to);
                    work.assert_equals_rebuild(&format!("step {step}, renamed only"));
                    // And with the save that may follow.
                    let content = std::fs::read_to_string(work.vault().join(to)).expect("read");
                    if below(2) == 0 {
                        work.save(to, Some(&content));
                    }
                }
            }
            _ => {
                let note = format!(
                    "---\ntype: {}\nk0: {}\nk1: {}\n---\nk2:: {}\nk0:: {}\n- [ ] t [due:: {}]\n",
                    ["p", "q"][below(2)],
                    LITERALS[below(LITERALS.len())],
                    LITERALS[below(LITERALS.len())],
                    LITERALS[below(LITERALS.len())],
                    LITERALS[below(LITERALS.len())],
                    LITERALS[below(LITERALS.len())],
                );
                work.save(&format!("n{}.md", below(4)), Some(&note));
            }
        }
        work.assert_equals_rebuild(&format!("step {step}"));
    }
}
