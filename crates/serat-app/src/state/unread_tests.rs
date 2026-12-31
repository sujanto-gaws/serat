//! The notes Serat could not read, from the index to the commands (#402, #404; US-05,
//! FR-NAV-01, FR-VLT-04, NFR-REL-01): the count, the list, and the two later tries. The
//! files are refused by the operating system, and freed without the watcher hearing of it,
//! so only the try under test can read them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::AppState;
use crate::cli::Boot;
use crate::ipc::{
    IndexRead, IndexState, IpcError, OpenVaultArgs, ReadFileArgs, UNREAD_NOTES_LIST_MAX,
    UnreadNote, UnreadNotesListArgs, UnreadReason,
};
use crate::settings::Settings;
use crate::startup::Startup;

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A file that the disk refuses until [`Refused::free`].
pub(crate) struct Refused {
    /// Held without sharing.
    #[cfg(windows)]
    lock: Option<std::fs::File>,
    #[cfg(unix)]
    path: PathBuf,
}

impl Refused {
    /// Refuse the file at `path`. `None`, with a line saying so, where rights do not stop
    /// a read (run as root).
    pub(crate) fn hold(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
            if std::fs::read(path).is_ok() {
                eprintln!("serat: skipped, this user reads files without the right to");
                return None;
            }
            Some(Self {
                path: path.to_path_buf(),
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .expect("lock");
            Some(Self { lock: Some(lock) })
        }
    }

    /// A new refused file `name` in `vault`, freed without an event there: on Unix it is
    /// held through its other name in `outside`.
    pub(crate) fn new(outside: &Path, vault: &Path, name: &str) -> Option<Self> {
        Self::holding(outside, vault, name, b"# Refused\n")
    }

    /// [`Refused::new`] with these bytes.
    fn holding(outside: &Path, vault: &Path, name: &str, bytes: &[u8]) -> Option<Self> {
        let inside = vault.join(name);
        #[cfg(unix)]
        {
            let outside = outside.join(name);
            std::fs::write(&outside, bytes).expect("fixture");
            std::fs::hard_link(&outside, &inside).expect("link");
            Self::hold(&outside)
        }
        #[cfg(windows)]
        {
            let _ = outside;
            std::fs::write(&inside, bytes).expect("fixture");
            Self::hold(&inside)
        }
    }

    pub(crate) fn free(&mut self) {
        #[cfg(windows)]
        drop(self.lock.take());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o644))
                .expect("chmod");
        }
    }
}

struct Dirs {
    vault: crate::TestDir,
    outside: crate::TestDir,
}

fn dirs(name: &str) -> Dirs {
    let make = |part: &str| {
        let dir = crate::test_temp_dir()
            .join(format!("serat-unread-{name}-{part}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture");
        std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
        crate::TestDir::new(dir)
    };
    Dirs {
        vault: make("vault"),
        outside: make("outside"),
    }
}

fn open(state: &AppState, root: &Path) {
    state
        .open_vault(OpenVaultArgs {
            root: root.display().to_string(),
        })
        .expect("open");
    wait_until("Ready", || {
        matches!(state.index_status().state, IndexState::Ready { .. })
    });
}

fn state() -> AppState {
    AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
}

fn wait_count(state: &AppState, count: u32) {
    wait_until(&format!("{count} unread notes"), || {
        state.index_status().unread_notes == Some(count)
    });
}

fn list(state: &AppState, offset: u32, limit: u32) -> (u32, Vec<UnreadNote>) {
    let args = UnreadNotesListArgs { offset, limit };
    match state.unread_notes_list(args).expect("list") {
        IndexRead::Ready { value } => (value.total, value.entries),
        IndexRead::NotReady { state } => panic!("not ready: {state:?}"),
    }
}

fn note(path: &str, reason: UnreadReason) -> UnreadNote {
    UnreadNote {
        path: path.to_owned(),
        reason,
    }
}

/// The try that is due 30 s from now, run now.
fn run_later_try(state: &AppState) {
    let indexer = Arc::clone(&state.open_lock().as_ref().expect("open").indexer);
    indexer.tick(Instant::now() + Duration::from_secs(31));
}

#[test]
fn unread_notes_are_counted_and_listed_and_a_fixed_one_leaves() {
    let dirs = dirs("listed");
    let root: PathBuf = dirs.vault.to_path_buf();
    std::fs::write(root.join("latin1.md"), [b'#', b' ', 0xE9, b'\n']).expect("fixture");
    std::fs::write(root.join("latin2.md"), [0xFF, b'\n']).expect("fixture");
    let state = state();
    assert_eq!(state.index_status().unread_notes, None, "no vault");
    let args = UnreadNotesListArgs {
        offset: 0,
        limit: 10,
    };
    assert!(matches!(
        state.unread_notes_list(args),
        Err(IpcError::VaultNotFound { .. })
    ));

    open(&state, &root);
    wait_count(&state, 2);
    assert_eq!(
        list(&state, 0, u32::MAX),
        (
            2,
            vec![
                note("latin1.md", UnreadReason::NotUtf8),
                note("latin2.md", UnreadReason::NotUtf8),
            ]
        )
    );
    assert_eq!(
        list(&state, 1, 1),
        (2, vec![note("latin2.md", UnreadReason::NotUtf8)])
    );

    // The watcher's own path: the count follows.
    std::fs::write(root.join("latin1.md"), "# fixed\n").expect("fix");
    wait_count(&state, 1);
}

#[test]
fn a_refused_note_that_is_opened_leaves_the_list() {
    let dirs = dirs("opened");
    let Some(mut refused) = Refused::new(&dirs.outside, &dirs.vault, "locked.md") else {
        return;
    };
    let state = state();
    open(&state, &dirs.vault);
    wait_count(&state, 1);
    assert_eq!(
        list(&state, 0, 10).1,
        vec![note("locked.md", UnreadReason::NotReadable)]
    );

    refused.free();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(state.index_status().unread_notes, Some(1), "nothing tried");
    state
        .read_file(ReadFileArgs {
            path: "locked.md".into(),
        })
        .expect("read");
    wait_count(&state, 0);
}

#[test]
fn a_refused_note_that_is_not_utf8_is_listed_as_that_once_opened() {
    let dirs = dirs("opened-latin");
    let Some(mut refused) = Refused::holding(&dirs.outside, &dirs.vault, "locked.md", &[0xFF])
    else {
        return;
    };
    let state = state();
    open(&state, &dirs.vault);
    wait_count(&state, 1);
    refused.free();
    let read = state.read_file(ReadFileArgs {
        path: "locked.md".into(),
    });
    assert!(matches!(read, Err(IpcError::NotUtf8 { .. })), "{read:?}");
    wait_until("the reason to change", || {
        list(&state, 0, 10).1 == vec![note("locked.md", UnreadReason::NotUtf8)]
    });
}

#[test]
fn a_page_is_cut_to_the_most_the_contract_allows() {
    let dirs = dirs("cut");
    let count = UNREAD_NOTES_LIST_MAX + 1;
    for i in 0..count {
        std::fs::write(dirs.vault.join(format!("n{i:04}.md")), [0xFF]).expect("fixture");
    }
    let state = state();
    open(&state, &dirs.vault);
    wait_count(&state, count);
    let (total, entries) = list(&state, 0, u32::MAX);
    assert_eq!(total, count);
    assert_eq!(entries.len(), UNREAD_NOTES_LIST_MAX as usize);
    assert_eq!(list(&state, UNREAD_NOTES_LIST_MAX, u32::MAX).1.len(), 1);
}

#[test]
fn a_refused_note_is_tried_once_more_after_a_rebuild_and_after_a_comparison() {
    let dirs = dirs("later");
    let Some(mut refused) = Refused::new(&dirs.outside, &dirs.vault, "locked.md") else {
        return;
    };
    let state = state();
    // The first open of this vault rebuilds.
    open(&state, &dirs.vault);
    wait_count(&state, 1);
    refused.free();
    run_later_try(&state);
    wait_count(&state, 0);
    state.close_vault();

    // The second only compares. A new file, since a note that has been read keeps its row.
    let Some(mut refused) = Refused::new(&dirs.outside, &dirs.vault, "later.md") else {
        return;
    };
    open(&state, &dirs.vault);
    wait_count(&state, 1);
    // The comparison has ended once the try is owed: it cannot be what reads the file.
    wait_until("the comparison to owe a try", || {
        let indexer = Arc::clone(&state.open_lock().as_ref().expect("open").indexer);
        indexer.later_try_owed()
    });
    refused.free();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(state.index_status().unread_notes, Some(1), "not yet due");
    run_later_try(&state);
    wait_count(&state, 0);
}
