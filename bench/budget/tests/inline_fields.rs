//! Inline fields reach the index through the real parser (task #240; FR-STR-03,
//! FR-STR-04, TC-031, US-10; ADR-0021 Amendment 1).
//!
//! Two oracles that the code under test did not write: the generator's manifest,
//! which counts the fields and code decoys it wrote into the benchmark vault, and the
//! fixture of `grammar/conformance.md`, read from that file.
//!
//! Here rather than in serat-index because this is the one place allowed to link the
//! parser and the index together.

use std::path::{Path, PathBuf};

use budget::preset;
use rusqlite::Connection;
use serat_index::{index_path, rebuild, schema};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let path =
            std::env::temp_dir().join(format!("budget-inline-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn index_of(work: &TempDir, vault: &Path) -> Connection {
    let source = serat_vault::Vault::open(vault).expect("open vault");
    let index = work.path().join("index");
    rebuild(&source, &serat_parse::CommonMarkParser, vault, &index).expect("rebuild");
    schema::open(&index_path(&index)).expect("open index")
}

fn inline_rows_equal_the_manifest(preset_name: &str) {
    let p = preset(preset_name).expect("preset");
    let work = TempDir::new(preset_name);
    let vault = work.path().join("vault");
    let manifest = vaultgen::generate(&vaultgen::Options {
        seed: vaultgen::DEFAULT_SEED,
        notes: p.notes,
        assets: p.assets,
        out: vault.clone(),
        manifest: None,
        jobs: None,
        force: true,
        quiet: true,
    })
    .expect("generate");
    assert!(manifest.content.decoy_fields > 0);

    let rows: i64 = index_of(&work, &vault)
        .query_row(
            "SELECT count(*) FROM fields WHERE source = 'inline'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(
        rows,
        i64::from(manifest.content.inline_fields),
        "inline rows in the index vs inline fields the generator wrote"
    );
}

#[test]
fn smoke_vault_inline_rows_equal_the_generators_count() {
    inline_rows_equal_the_manifest("smoke");
}

#[test]
fn the_20k_vault_inline_rows_equal_the_generators_count() {
    inline_rows_equal_the_manifest("20k");
}

/// Write every `` `path.md` `` + ```` ```markdown ```` pair of the fixture section.
fn write_conformance_fixture(vault: &Path) {
    let suite = include_str!("../../../grammar/conformance.md");
    let fixture = suite
        .split_once("### 2.2 Vault")
        .and_then(|(_, rest)| rest.split_once("## 3. Cases"))
        .expect("the fixture section")
        .0;
    let mut written = 0;
    for (before, after) in fixture
        .split("\n```markdown\n")
        .zip(fixture.split("\n```markdown\n").skip(1))
    {
        let path = before
            .trim_end()
            .rsplit('\n')
            .next()
            .expect("a line")
            .trim_matches('`');
        let (body, _) = after.split_once("\n```\n").expect("a closed block");
        let file = vault.join(path);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
        std::fs::write(file, format!("{body}\n")).expect("write");
        written += 1;
    }
    assert!(written >= 9, "only {written} fixture notes found");
}

#[test]
fn the_conformance_fixture_splits_note_and_task_fields() {
    let work = TempDir::new("conformance");
    let vault = work.path().join("vault");
    write_conformance_fixture(&vault);
    let conn = index_of(&work, &vault);
    let rows = |sql: &str| -> Vec<String> {
        conn.prepare(sql)
            .expect("prepare")
            .query_map([], |r| r.get::<_, String>(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };

    // anchor-task-rows: the three `est` on task lines are not the note's.
    assert_eq!(
        rows(
            "SELECT f.val_text || ':' || f.on_task FROM fields f JOIN notes n ON n.id = f.note_id
              WHERE n.path = 'work/report.md' AND f.key = 'est' ORDER BY f.id"
        ),
        ["5:0", "6:1", "4:1", "9:1"]
    );
    // note-field-not-from-task and note-missing-when-only-on-task.
    assert_eq!(
        rows(
            "SELECT t.text || ':' || coalesce(t.due, '-') || ':' || coalesce(t.owner, '-')
                    || ':' || coalesce(t.est, '-')
               FROM tasks t JOIN notes n ON n.id = t.note_id ORDER BY n.path, t.byte_start"
        ),
        [
            "Draft:-:-:6.0",
            "Review:-:-:4.0",
            "Outline:-:-:9.0",
            "Send survey:2026-02-20:Ben:2.0",
        ]
    );
    assert_eq!(
        rows(
            "SELECT n.path FROM notes n WHERE n.type = 'task' AND NOT EXISTS
               (SELECT 1 FROM fields f WHERE f.note_id = n.id AND f.key = 'due' AND f.on_task = 0)"
        ),
        ["work/survey.md"]
    );
    // inline-quoted: quotes removed, and text.
    assert_eq!(
        rows(
            "SELECT val_text || ':' || lit_kind || ':' || coalesce(val_date, '-')
               FROM fields WHERE key = 'mood'"
        ),
        ["2026-02-28:text:-"]
    );
    // anchor-repeated and anchor-uncoerced.
    assert_eq!(
        rows(
            "SELECT f.key || ':' || f.val_text || ':' || f.lit_kind FROM fields f
               JOIN notes n ON n.id = f.note_id
              WHERE n.path = 'projects/eos.md' AND f.key IN ('status', 'due') ORDER BY f.id"
        ),
        ["status:active:text", "due:soon:text", "status:doing:text"]
    );
}
