//! `type_registry` and `note_warnings` against a real vault, writer and index (task #370;
//! FR-STR-01, US-09). The reads and their limits are `serat_index`'s and are tested
//! there; here is what a command answers in each state.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::cli::Boot;
use crate::index::{IndexOpen, index_dir_for};
use crate::ipc::{
    DeclaredKind, IndexRead, IndexState, IpcError, NotePathArgs, NoteWarnings, OpenVaultArgs,
    TypeCheck, TypeRegistry, TypeWarning,
};
use crate::startup::Startup;
use crate::state::AppState;

const PROJECT_TYPE: &str = "---\ntype: type\nfields:\n  - name: status\n    type: text\n    required: true\n    values: [doing, done]\n    default: doing\n  - name: ratings\n    type: list\n    items: number\n  - name: due\n    type: date\n  - name: urgent\n    type: boolean\n---\n";
// Its one entry is refused.
const BROKEN_TYPE: &str = "---\ntype: type\nfields:\n  - name: to\n    type: link\n---\n";

struct Open {
    state: AppState,
    dir: tempfile::TempDir,
}

fn bare_state() -> AppState {
    AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        crate::settings::Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
}

fn vault(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for (path, text) in files {
        let full = dir.path().join(path);
        std::fs::create_dir_all(full.parent().expect("parent")).expect("dir");
        std::fs::write(full, text).expect("fixture");
    }
    dir
}

fn args(dir: &Path) -> OpenVaultArgs {
    OpenVaultArgs {
        root: dir.display().to_string(),
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn path(path: &str) -> NotePathArgs {
    NotePathArgs {
        path: path.to_owned(),
    }
}

impl Open {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = vault(files);
        let state = bare_state();
        state.open_vault(args(dir.path())).expect("open");
        wait_until("Ready", || {
            matches!(state.index_status().state, IndexState::Ready { .. })
        });
        Self { state, dir }
    }

    fn database(&self) -> std::path::PathBuf {
        let root = std::fs::canonicalize(self.dir.path()).expect("root");
        serat_index::index_path(&index_dir_for(&root))
    }

    fn registry(&self) -> TypeRegistry {
        match self.state.type_registry().expect("type_registry") {
            IndexRead::Ready { value } => value,
            other @ IndexRead::NotReady { .. } => panic!("{other:?}"),
        }
    }

    fn answer(&self, at: &str) -> Option<NoteWarnings> {
        match self.state.note_warnings(path(at)).expect("note_warnings") {
            IndexRead::Ready { value } => value,
            other @ IndexRead::NotReady { .. } => panic!("{other:?}"),
        }
    }

    fn warnings(&self, at: &str) -> NoteWarnings {
        self.answer(at).expect("read by the index")
    }
}

#[test]
fn the_registry_and_a_checked_note_are_answered_in_the_contracts_terms() {
    let open = Open::new(&[
        ("_types/project.md", PROJECT_TYPE),
        (
            "a.md",
            "---\ntype: project\nstatus: later\nratings: [x]\n---\n",
        ),
        ("b.md", "---\ntype: project\n---\n"),
        ("c.md", "---\ntype: project\nstatus: [doing, done]\n---\n"),
        ("_types/broken.md", BROKEN_TYPE),
    ]);
    let registry = serde_json::to_value(open.registry()).expect("json");
    assert_eq!(
        registry,
        serde_json::json!({
            "truncated": false,
            "types": [{ "name": "broken", "fields": [] }, { "name": "project", "fields": [
                { "name": "status", "kind": "text", "list": false, "required": true,
                  "values": ["doing", "done"], "default": ["doing"] },
                { "name": "ratings", "kind": "number", "list": true, "required": false,
                  "values": null, "default": null },
                { "name": "due", "kind": "date", "list": false, "required": false,
                  "values": null, "default": null },
                { "name": "urgent", "kind": "boolean", "list": false, "required": false,
                  "values": null, "default": null },
            ]}],
        })
    );

    let found = open.warnings("a.md");
    assert_eq!(found.check, TypeCheck::Checked);
    assert_eq!(found.type_name.as_deref(), Some("project"));
    assert_eq!(
        found.indexed_hash,
        open.state
            .read_file(crate::ipc::ReadFileArgs {
                path: "a.md".into()
            })
            .expect("read")
            .hash
    );
    assert_eq!(
        found.warnings,
        [
            TypeWarning::NotInValues {
                field: "status".into(),
                value: "later".into(),
            },
            TypeWarning::NotCoercible {
                field: "ratings".into(),
                value: "x".into(),
                expected: DeclaredKind::Number,
            },
        ]
    );
    assert_eq!(found.total, 2);
    assert_eq!(
        open.warnings("b.md").warnings,
        [TypeWarning::Missing {
            field: "status".into()
        }]
    );
    assert_eq!(
        open.warnings("c.md").warnings,
        [TypeWarning::SeveralValues {
            field: "status".into(),
            count: 2,
        }]
    );
    assert_eq!(
        open.warnings("_types/broken.md").check,
        TypeCheck::TypeNote {
            problems: vec!["entry 1 refused: `link` is not a kind".into()]
        }
    );
    let type_note = open.warnings("_types/project.md");
    assert_eq!(
        type_note.check,
        TypeCheck::TypeNote {
            problems: Vec::new()
        }
    );
}

#[test]
fn a_note_with_no_type_or_an_unknown_one_is_undeclared() {
    let open = Open::new(&[
        ("_types/project.md", PROJECT_TYPE),
        ("plain.md", "# Plain\n"),
        ("unknown.md", "---\ntype: recipe\n---\n"),
        ("case.md", "---\ntype: Project\n---\n"),
    ]);
    let plain = open.warnings("plain.md");
    assert_eq!(
        (plain.check, plain.type_name, plain.warnings, plain.total),
        (TypeCheck::Undeclared, None, Vec::new(), 0)
    );
    let unknown = open.warnings("unknown.md");
    assert_eq!(unknown.check, TypeCheck::Undeclared);
    assert_eq!(unknown.type_name.as_deref(), Some("recipe"));
    assert_eq!(unknown.total, 0);
    let case = open.warnings("case.md");
    assert_eq!(case.check, TypeCheck::Undeclared);
    assert_eq!(
        case.warnings,
        [TypeWarning::TypeCase {
            written: "Project".into(),
            declared: "project".into(),
        }]
    );
}

#[test]
fn a_bad_path_is_refused_and_a_note_the_index_has_not_read_is_null() {
    let open = Open::new(&[("a.md", "a\n")]);
    for bad in ["../outside.md", "/etc/hosts", "a/../../outside.md", ""] {
        assert!(
            matches!(
                open.state.note_warnings(path(bad)),
                Err(IpcError::PathEscapesVault { .. })
            ),
            "{bad:?}"
        );
    }
    assert_eq!(open.answer("never-there.md"), None);

    assert!(open.answer("a.md").is_some());
    std::fs::remove_file(open.dir.path().join("a.md")).expect("delete");
    wait_until("the delete to be indexed", || open.answer("a.md").is_none());
}

#[test]
fn a_type_being_recoerced_is_updating_and_the_registry_still_answers() {
    let open = Open::new(&[
        ("_types/project.md", PROJECT_TYPE),
        ("a.md", "---\ntype: project\nstatus: later\n---\n"),
    ]);
    assert_eq!(open.warnings("a.md").total, 1);
    // The writer finishes whatever is marked when it first gets to it, which may be
    // after `Ready`. A flush is answered after that (#431).
    wait_until("the writer", || open.state.flush_index_for_bench());
    // What the writer leaves while it re-coerces; it is now idle, so the mark stays.
    Connection::open(open.database())
        .expect("db")
        .execute("INSERT INTO types_stale (name) VALUES ('project')", [])
        .expect("mark");
    let found = open.warnings("a.md");
    assert_eq!(found.check, TypeCheck::Updating);
    assert_eq!((found.warnings, found.total), (Vec::new(), 0));
    assert_eq!(open.registry().types.len(), 1);
}

#[test]
fn before_the_index_is_ready_both_report_the_state() {
    // An opener that does not finish in time keeps the state at `Opening`.
    struct Slow;
    impl IndexOpen for Slow {
        fn install_commit_observer(&mut self, _: serat_index::CommitObserver) {}

        fn open(&mut self, _: &Path, _: &Path, _: &dyn Fn(IndexState)) {
            std::thread::sleep(Duration::from_secs(5));
        }

        fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
            let _ = folder;
        }
    }
    let dir = vault(&[("a.md", "a\n")]);
    let state = bare_state();
    state.open_vault_with(args(dir.path()), Slow).expect("open");
    let opening = IndexState::Opening { reason: None };
    match state.type_registry().expect("type_registry") {
        IndexRead::NotReady { state } => assert_eq!(state, opening),
        other @ IndexRead::Ready { .. } => panic!("{other:?}"),
    }
    match state.note_warnings(path("a.md")).expect("note_warnings") {
        IndexRead::NotReady { state } => assert_eq!(state, opening),
        other @ IndexRead::Ready { .. } => panic!("{other:?}"),
    }
}

#[test]
fn with_no_vault_open_both_are_refused_by_name() {
    let state = bare_state();
    assert!(matches!(
        state.type_registry(),
        Err(IpcError::VaultNotFound { .. })
    ));
    assert!(matches!(
        state.note_warnings(path("a.md")),
        Err(IpcError::VaultNotFound { .. })
    ));
}

/// What `contracts/ipc.rs` counts against the 256 KiB of the warnings.
fn warning_bytes(warnings: &[TypeWarning]) -> usize {
    warnings
        .iter()
        .map(|warning| {
            64 + match warning {
                TypeWarning::NotCoercible { field, value, .. }
                | TypeWarning::NotInValues { field, value } => field.len() + value.len(),
                TypeWarning::Missing { field }
                | TypeWarning::Unreadable { field, .. }
                | TypeWarning::SeveralValues { field, .. } => field.len(),
                TypeWarning::TypeCase { written, declared } => written.len() + declared.len(),
            }
        })
        .sum()
}

/// What `contracts/ipc.rs` counts against the 256 KiB of the registry.
fn registry_bytes(registry: &TypeRegistry) -> usize {
    let strings = |list: &Option<Vec<String>>| {
        list.iter()
            .flatten()
            .map(|item| 8 + item.len())
            .sum::<usize>()
    };
    registry
        .types
        .iter()
        .map(|t| {
            let fields = t
                .fields
                .iter()
                .map(|f| 64 + f.name.len() + strings(&f.values) + strings(&f.default));
            64 + t.name.len() + fields.sum::<usize>()
        })
        .sum()
}

fn required_fields(name: &str, count: usize, pad: usize) -> String {
    let mut text = format!("---\ntype: type\nname: {name}\nfields:\n");
    for i in 0..count {
        text.push_str(&format!(
            "  - name: f{i:03}{}\n    required: true\n",
            "é".repeat(pad)
        ));
    }
    text.push_str("---\n");
    text
}

#[test]
fn answers_at_their_limits_hold_no_more_than_the_contract_allows() {
    let many = required_fields("many", 300, 0);
    // 2,000 bytes of name each, so the bytes stop the list before the count does.
    let long = required_fields("long", 150, 1_000);
    // Each declaration counts about 100 KB: two fit, the third does not.
    let big = |name: &str| required_fields(name, 100, 500);
    let (x, y, z) = (big("x"), big("y"), big("z"));
    let wide = format!("---\ntype: many\nf000: {}\n---\n", "é".repeat(1_000));
    let open = Open::new(&[
        ("_types/many.md", many.as_str()),
        ("_types/long.md", long.as_str()),
        ("_types/x.md", x.as_str()),
        ("_types/y.md", y.as_str()),
        ("_types/z.md", z.as_str()),
        ("many.md", "---\ntype: many\n---\n"),
        ("long.md", "---\ntype: long\n---\n"),
        ("wide.md", wide.as_str()),
    ]);

    let counted = open.warnings("many.md");
    assert_eq!((counted.warnings.len(), counted.total), (200, 300));
    assert!(warning_bytes(&counted.warnings) <= 256 * 1024);

    let sized = open.warnings("long.md");
    assert_eq!(sized.total, 150);
    assert!(!sized.warnings.is_empty() && sized.warnings.len() < 150);
    assert!(warning_bytes(&sized.warnings) <= 256 * 1024);
    assert_eq!(open.warnings("wide.md").total, 299);

    let registry = open.registry();
    assert!(registry.truncated);
    assert!(!registry.types.is_empty());
    assert!(registry_bytes(&registry) <= 256 * 1024);
}
