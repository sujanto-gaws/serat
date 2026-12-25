//! Only an explicit open downloads an online-only file (ADR-0018 items 5, 8 to 10, C6 to
//! C8; FR-VLT-12, US-43). Every command that could download is called on a marked file and
//! the opens at serat-vault's gate are counted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serat_core::VaultPath;

use super::{AppState, OpenHooks};
use crate::cli::Boot;
use crate::ipc::{
    AssetArgs, IndexState, IpcError, NoteBufferArgs, OpenVaultArgs, ReadAssetRangeArgs,
    ReadFileArgs, SwitcherCorpus, SwitcherQueryArgs, TreeMessage,
};
use crate::settings::Settings;
use crate::startup::Startup;

pub(super) fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A vault with a repository, a `.gitignore`, a note and a PDF, the last three of them
/// online-only while `freed` holds.
pub(super) struct Cloud {
    pub(super) dir: crate::TestDir,
    pub(super) state: AppState,
    pub(super) freed: Arc<AtomicBool>,
}

pub(super) fn cloud(name: &str) -> Cloud {
    cloud_with(name, |_| {})
}

pub(super) fn cloud_with(name: &str, adjust: impl FnOnce(&mut OpenHooks)) -> Cloud {
    let dir = crate::test_temp_dir().join(format!("serat-cloud-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".git")).expect("fixture");
    std::fs::write(dir.join(".gitignore"), "target\n").expect("fixture");
    std::fs::write(dir.join("cold.md"), "# Cold\n").expect("fixture");
    std::fs::write(dir.join("cold.pdf"), "%PDF").expect("fixture");
    std::fs::write(dir.join("warm.md"), "# Warm\n").expect("fixture");
    let dir = crate::TestDir::new(dir);
    let freed = Arc::new(AtomicBool::new(true));
    let marked = Arc::clone(&freed);
    let landed = Arc::clone(&freed);
    let mut hooks = OpenHooks {
        not_local: Some(Arc::new(move |rel| {
            marked.load(Ordering::SeqCst) && rel != "warm.md"
        })),
        after_download: Some(Arc::new(move || landed.store(false, Ordering::SeqCst))),
        ..OpenHooks::default()
    };
    adjust(&mut hooks);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(hooks);
    state
        .open_vault(OpenVaultArgs {
            root: dir.display().to_string(),
        })
        .expect("open");
    wait_until("Ready", || {
        matches!(state.index_status().state, IndexState::Ready { .. })
    });
    // The opener's rebuild reads through a `Vault` of its own, without the seam, so the
    // rows are demoted as the watcher would demote files freed just now.
    let paths = ["cold.md", "cold.pdf"].map(|p| VaultPath::new(p).expect("path"));
    let indexer = Arc::clone(&state.open_lock().as_ref().expect("open").indexer);
    indexer.index_paths(&paths);
    let cloud = Cloud { dir, state, freed };
    wait_until("path-only rows", || {
        local_in_index(&cloud, "cold.md") == Some(false)
            && local_in_index(&cloud, "cold.pdf") == Some(false)
    });
    cloud
}

pub(super) fn opens(state: &AppState) -> usize {
    state.vault().expect("vault").byte_opens()
}

fn read(path: &str, hydrate: bool) -> ReadFileArgs {
    ReadFileArgs {
        path: path.to_owned(),
        hydrate,
    }
}

fn not_local(path: &str) -> IpcError {
    IpcError::NotLocal {
        path: path.to_owned(),
    }
}

pub(super) fn local_in_index(cloud: &Cloud, path: &str) -> Option<bool> {
    let conn = rusqlite::Connection::open(cloud.dir.join(".serat").join("index.db")).ok()?;
    conn.query_row("SELECT local FROM notes WHERE path = ?1", [path], |row| {
        row.get(0)
    })
    .ok()
}

#[test]
fn no_command_opens_an_online_only_file_unless_told_to() {
    let cloud = cloud("refuse");
    let state = &cloud.state;
    let before = opens(state);
    let buffer = |path: &str| NoteBufferArgs {
        path: path.to_owned(),
        base_hash: "00".repeat(32),
    };

    assert_eq!(
        state.read_file(read("cold.md", false)).map(|f| f.text),
        Err(not_local("cold.md"))
    );
    assert_eq!(
        state.note_opened(&buffer("cold.md")),
        Err(not_local("cold.md"))
    );
    assert_eq!(
        state.request_external_diff(&buffer("cold.md")).map(|_| ()),
        Err(not_local("cold.md"))
    );
    let info = state
        .asset_info(AssetArgs {
            path: "cold.pdf".to_owned(),
            hydrate: false,
        })
        .expect("info without opening");
    assert_eq!((info.local, info.etag, info.bytes), (Some(false), None, 4));
    assert_eq!(
        state.read_asset_range(ReadAssetRangeArgs {
            path: "cold.pdf".to_owned(),
            start: 0,
            len: 4,
            if_match: None,
        }),
        Err(not_local("cold.pdf"))
    );
    state.gitignore_offer_status().expect("status");
    assert_eq!(opens(state), before);
}

#[test]
fn an_explicit_read_downloads_that_file_and_queues_it_for_indexing() {
    let cloud = cloud("hydrate");
    assert_eq!(local_in_index(&cloud, "cold.md"), Some(false));
    wait_until("count 2", || {
        cloud.state.index_status().not_local == Some(2)
    });

    let file = cloud.state.read_file(read("cold.md", true)).expect("read");

    assert_eq!(file.text, "# Cold\n");
    assert!(!cloud.freed.load(Ordering::SeqCst), "the re-queue ran");
    wait_until("the row becomes local", || {
        local_in_index(&cloud, "cold.md") == Some(true)
    });
    wait_until("count 1", || {
        cloud.state.index_status().not_local == Some(1)
    });
}

#[test]
fn asset_info_with_hydrate_downloads_the_asset() {
    let cloud = cloud("asset");
    let before = opens(&cloud.state);
    let info = cloud
        .state
        .asset_info(AssetArgs {
            path: "cold.pdf".to_owned(),
            hydrate: true,
        })
        .expect("info");
    assert!(opens(&cloud.state) > before);
    // A local file is not read through: one open, `asset_info`'s own.
    let before = opens(&cloud.state);
    cloud
        .state
        .asset_info(AssetArgs {
            path: "warm.md".to_owned(),
            hydrate: true,
        })
        .expect("info");
    assert_eq!(opens(&cloud.state), before + 1);
    assert!(info.etag.is_some());
    assert_ne!(info.local, Some(false));
}

#[test]
fn the_tree_and_the_switcher_mark_online_only_files() {
    let cloud = cloud("marks");
    let state = &cloud.state;
    let log: Arc<Mutex<Vec<TreeMessage>>> = Arc::default();
    let sink = Arc::clone(&log);
    state
        .open_tree(Arc::new(move |message| {
            sink.lock().expect("log").push(message);
            true
        }))
        .expect("tree");
    let shown = |name: &str| {
        let log = log.lock().expect("log");
        log.iter()
            .rev()
            .find_map(|message| match message {
                TreeMessage::Listing { entries, .. } => entries.iter().find(|e| e.name == name),
                TreeMessage::Upsert { entry, .. } => (entry.name == name).then_some(entry),
                _ => None,
            })
            .map(|entry| entry.local)
    };
    wait_until("the marks", || {
        shown("cold.md") == Some(Some(false))
            && shown("cold.pdf") == Some(Some(false))
            && shown("warm.md").is_some()
    });
    assert_ne!(shown("warm.md"), Some(Some(false)));

    let mut seq = 0;
    wait_until("the switcher", || {
        seq += 1;
        let answer = state.switcher_query(&SwitcherQueryArgs {
            seq,
            query: "cold".to_owned(),
            limit: 10,
        });
        answer.corpus == SwitcherCorpus::Index
            && answer.items.iter().any(|i| i.path == "cold.md" && !i.local)
    });

    // Downloaded: the mark goes.
    state.read_file(read("cold.md", true)).expect("read");
    wait_until("the mark to go", || shown("cold.md") == Some(None));
}
