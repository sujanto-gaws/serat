//! The vault's folder goes away, or another one takes its place (task #399).
#![allow(clippy::disallowed_methods)] // Test code reads and builds its own fixtures.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use serat_core::{ContentHash, VaultPath};

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serat_core::{AssetLocator as _, FolderProblem, NoteSource as _};

use crate::folder::{Step, TokenKeeper, create_below, is_token_name, not_there, serat_dir_with};
use crate::{Edit, Expect, FolderAnswer, Position, TokenLook, Vault, VaultError, hash_bytes};

const NOT_THERE: &str = "the vault folder is not there";
const NOT_RECOGNISED: &str = "the vault folder is not recognised; reconnect your drive, or copy \
                              unsaved text to another app and start Serat again";

const NOTES: [&str; 2] = ["top.md", "notes/a.md"];

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    vault: Vault,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("fixture");
        let root = dir.path().join("vault");
        fs::create_dir_all(root.join("notes")).expect("fixture");
        for note in NOTES {
            fs::write(root.join(note), "old\n").expect("fixture");
        }
        let vault = Vault::open(&root).expect("open");
        Self { dir, root, vault }
    }

    /// The drive goes: the vault's folder is elsewhere.
    fn away(&self) -> PathBuf {
        let away = self.dir.path().join("away");
        fs::rename(&self.root, &away).expect("move");
        away
    }

    /// An empty folder stands where it was, as a mount point does.
    fn empty_in_place(&self) -> PathBuf {
        let away = self.away();
        fs::create_dir(&self.root).expect("empty");
        away
    }

    fn back(&self, away: &Path) {
        let _ = fs::remove_dir_all(&self.root);
        fs::rename(away, &self.root).expect("return");
    }

    fn save(&self, note: &str) -> Result<(), VaultError> {
        let now = fs::read(self.root.join(note)).unwrap_or_else(|_| b"old\n".to_vec());
        self.vault
            .write_patch(&path(note), hash_bytes(&now), &[edit()])
            .map(|_| ())
    }

    fn new_note(&self, note: &str) -> Result<ContentHash, VaultError> {
        self.vault
            .write_atomic_if(&path(note), Expect::Absent, b"new\n")
            .map(|written| written.hash)
    }

    fn tokens(&self, root: &Path) -> Vec<String> {
        let Ok(entries) = fs::read_dir(root.join(".serat")) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| is_token_name(name))
            .collect()
    }
}

fn path(note: &str) -> VaultPath {
    VaultPath::new(note).expect("path")
}

fn edit() -> Edit {
    let at = Position { line: 0, col: 0 };
    Edit {
        from: at,
        to: at,
        insert: "x".to_owned(),
    }
}

fn said(result: Result<impl std::fmt::Debug, VaultError>) -> String {
    match result {
        // The folder's two answers have a variant of their own, and no other text.
        Err(VaultError::VaultFolder { problem, .. }) => problem.to_string(),
        Err(VaultError::Io { message, .. }) => {
            assert!(
                message != NOT_THERE && message != NOT_RECOGNISED,
                "the folder's answer as a plain io error"
            );
            message
        }
        other => panic!("not refused as the folder: {other:?}"),
    }
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).expect("dir").next().is_none()
}

/// Every write there is, against a folder that must not be written to.
fn refuses_every_write(f: &Fixture, message: &str) {
    for note in NOTES {
        assert_eq!(said(f.save(note)), message, "{note}");
    }
    for note in ["new.md", "notes/new.md", "deep/er/new.md"] {
        assert_eq!(said(f.new_note(note)), message, "{note}");
        assert_eq!(said(f.vault.write_atomic(&path(note), b"new\n")), message);
    }
    assert_eq!(said(f.vault.append_gitignore_entry()), message);
    assert_eq!(
        said(f.vault.update_prefs(|_| Some(b"{}".to_vec()))),
        message
    );
    assert_eq!(
        said(f.vault.update_history(|_| Some(b"{}".to_vec()))),
        message
    );
}

#[test]
fn nothing_is_made_where_a_missing_folder_was() {
    let f = Fixture::new();
    let away = f.away();
    refuses_every_write(&f, NOT_THERE);
    assert!(!f.root.exists());
    f.back(&away);
    f.save("top.md").expect("back");
    f.new_note("deep/er/new.md").expect("back");
}

#[test]
fn nothing_is_written_into_an_empty_folder_in_its_place() {
    let f = Fixture::new();
    let away = f.empty_in_place();
    refuses_every_write(&f, NOT_RECOGNISED);
    assert!(is_empty(&f.root));
    f.back(&away);
    f.save("notes/a.md").expect("back");
}

#[test]
fn a_note_that_is_really_gone_is_still_not_found() {
    let f = Fixture::new();
    fs::remove_file(f.root.join("top.md")).expect("delete");
    let answer = f
        .vault
        .write_patch(&path("top.md"), hash_bytes(b"old\n"), &[edit()]);
    assert!(
        matches!(answer, Err(VaultError::NotFound { .. })),
        "{answer:?}"
    );
}

/// Everything that reads or stats a note, and what each said.
fn reads(f: &Fixture, note: &str) -> Vec<(&'static str, Result<(), VaultError>)> {
    let vault = &f.vault;
    let at = path(note);
    let absolute = f.root.join(note);
    vec![
        ("read", vault.read(&at).map(drop)),
        ("read_hydrating", vault.read_hydrating(&at).map(drop)),
        ("load", vault.load(&at).map(drop)),
        ("bulk load", vault.bulk().load(&at).map(drop)),
        ("stat", vault.stat(&at).map(drop)),
        ("locality", vault.locality(&at).map(drop)),
        ("locate", vault.locate(&at).map(drop)),
        (
            "hydrate_with",
            vault.hydrate_with(&at, |_| std::ops::ControlFlow::Continue(())),
        ),
        ("open_cold", vault.open_cold(&absolute, note, 0).map(drop)),
        (
            "diff_against_disk",
            vault
                .diff_against_disk(&at, hash_bytes(b"old\n"), "old\n")
                .map(drop),
        ),
    ]
}

#[test]
fn no_read_and_no_stat_says_not_found_of_a_folder_that_is_not_the_vaults() {
    let f = Fixture::new();
    let problem = |expected| {
        for note in NOTES {
            for (what, answer) in reads(&f, note) {
                assert!(
                    matches!(&answer, Err(VaultError::VaultFolder { problem, path })
                        if *problem == expected && path == note),
                    "{what} {note}: {answer:?}"
                );
            }
        }
    };
    let away = f.away();
    problem(FolderProblem::Missing);
    fs::create_dir(&f.root).expect("empty");
    problem(FolderProblem::NotRecognised);
    assert!(is_empty(&f.root));
    f.back(&away);
    for (what, answer) in reads(&f, "top.md") {
        answer.unwrap_or_else(|e| panic!("{what}: {e}"));
    }
}

#[test]
fn a_walk_of_a_folder_that_is_not_the_vaults_lists_nothing() {
    let f = Fixture::new();
    let sub = path("deep");
    let walks = || {
        [
            f.vault.walk().map(drop),
            f.vault.walk_dir(&sub).map(drop),
            f.vault.walk_tree("", |_, _| {}).map(drop),
            f.vault.walk_tree_with_metadata("", |_, _| {}).map(drop),
        ]
    };
    let refused = |expected| {
        for walk in walks() {
            assert!(
                matches!(&walk, Err(VaultError::VaultFolder { problem, .. })
                    if *problem == expected),
                "{walk:?}"
            );
        }
    };
    let away = f.away();
    refused(FolderProblem::Missing);
    fs::create_dir(&f.root).expect("empty");
    refused(FolderProblem::NotRecognised);
    f.back(&away);
    for walk in walks() {
        walk.expect("the vault's own folder");
    }
    assert!(!f.vault.walk().expect("walk").is_empty());
    let under = f.vault.walk_dir(&sub).expect("walk");
    // A folder that is really gone from the vault still lists nothing, without error.
    assert!(under.is_empty(), "{under:?}");
    assert!(f.vault.walk_dir(&path("no-such")).expect("gone").is_empty());
}

/// Two subfolders, so that a walk has a directory after the one it fails in.
fn two_folders(f: &Fixture) {
    for sub in ["one", "two"] {
        fs::create_dir(f.root.join(sub)).expect("fixture");
        fs::write(f.root.join(sub).join("n.md"), "old\n").expect("fixture");
    }
}

/// Takes the folder away at the first call and brings it back at the second.
fn gone_for_one_step(f: &Fixture) -> impl FnMut() + 'static {
    let (root, away) = (f.root.clone(), f.dir.path().join("away"));
    let mut step = 0;
    move || {
        step += 1;
        match step {
            1 => fs::rename(&root, &away).expect("go"),
            2 => fs::rename(&away, &root).expect("return"),
            _ => {}
        }
    }
}

fn missing<T: std::fmt::Debug>(walk: Result<T, VaultError>) {
    assert!(
        matches!(
            walk,
            Err(VaultError::VaultFolder {
                problem: FolderProblem::Missing,
                ..
            })
        ),
        "{walk:?}"
    );
}

#[test]
fn a_folder_gone_and_back_during_a_walk_gives_no_short_listing() {
    let f = Fixture::new();
    two_folders(&f);
    let mut step = gone_for_one_step(&f);
    crate::walk::before_directory::set(move |rel| {
        if !rel.is_empty() {
            step();
        }
    });
    missing(f.vault.walk());
    crate::walk::before_directory::set(|_| {});
    // The hook stopped at its first step.
    fs::rename(f.dir.path().join("away"), &f.root).expect("return");

    for metadata in [false, true] {
        let mut step = gone_for_one_step(&f);
        let listed = |_: &str, _| step();
        missing(if metadata {
            f.vault.walk_tree_with_metadata("", listed)
        } else {
            f.vault.walk_tree("", listed)
        });
        fs::rename(f.dir.path().join("away"), &f.root).expect("return");
    }
    f.vault.walk().expect("the folder is back");
}

#[test]
fn a_lost_walk_leaves_the_refused_names_as_they_were() {
    let mut f = Fixture::new();
    f.vault = f.vault.clone().with_platform(serat_core::Platform::Windows);
    if fs::write(f.root.join("CON.md"), "x").is_err() {
        return;
    }
    f.vault.walk().expect("walk");
    let refused = f.vault.refusals().len();
    assert_eq!(refused, 1);
    let away = f.away();
    assert!(f.vault.walk().is_err());
    assert!(f.vault.walk_dir(&path("notes")).is_err());
    assert!(f.vault.walk_tree("", |_, _| {}).is_err());
    fs::create_dir(&f.root).expect("empty");
    assert!(f.vault.walk().is_err());
    assert!(f.vault.walk_tree("", |_, _| {}).is_err());
    assert_eq!(f.vault.refusals().len(), refused);
    f.back(&away);
}

// --- An absence needs a witness. ---

/// A vault whose token cannot be written, opened with or without `.serat/`.
fn one_proof(serat: bool) -> Fixture {
    let mut f = Fixture::new();
    if serat {
        fs::create_dir(f.root.join(".serat")).expect("fixture");
        f.vault = Vault::open(&f.root).expect("open");
    }
    f.vault.with_one_proof();
    f
}

/// The same folder answers with an identity other than the one from the opening.
fn other_identity(f: &mut Fixture) {
    f.vault.identity = crate::FileIdentity::look(f.dir.path()).ok();
}

fn walks(f: &Fixture) -> [Result<(), VaultError>; 4] {
    [
        f.vault.walk().map(drop),
        f.vault.walk_dir(&path("notes")).map(drop),
        f.vault.walk_tree("", |_, _| {}).map(drop),
        f.vault.walk_tree_with_metadata("", |_, _| {}).map(drop),
    ]
}

fn unrecognised<T: std::fmt::Debug>(answer: &Result<T, VaultError>) {
    assert!(
        matches!(
            answer,
            Err(VaultError::VaultFolder {
                problem: FolderProblem::NotRecognised,
                ..
            })
        ),
        "{answer:?}"
    );
}

fn not_found<T: std::fmt::Debug>(answer: &Result<T, VaultError>) {
    assert!(
        matches!(answer, Err(VaultError::NotFound { .. })),
        "{answer:?}"
    );
}

#[test]
fn an_empty_folder_is_no_witness_where_serat_has_been() {
    let f = one_proof(true);
    let away = f.empty_in_place();
    for (what, answer) in reads(&f, "top.md") {
        println!("{what}");
        unrecognised(&answer);
    }
    walks(&f).iter().for_each(unrecognised);
    unrecognised(&f.save("top.md"));
    assert!(is_empty(&f.root));
    f.back(&away);
    for (what, answer) in reads(&f, "top.md") {
        answer.unwrap_or_else(|e| panic!("{what}: {e}"));
    }
    walks(&f).into_iter().for_each(|w| w.expect("walk"));
    f.save("top.md").expect("back");
}

#[test]
fn another_identity_with_serat_there_changes_nothing() {
    let mut f = one_proof(true);
    other_identity(&mut f);
    fs::remove_file(f.root.join("top.md")).expect("delete");
    not_found(&f.vault.read(&path("top.md")));
    walks(&f).into_iter().for_each(|w| w.expect("walk"));
    f.save("notes/a.md").expect("save");
    f.new_note("new/er.md").expect("a new note in a new folder");

    // With `.serat/` deleted too, what is there still serves, and nothing is missed.
    fs::remove_dir(f.root.join(".serat")).expect("delete");
    f.vault.read(&path("notes/a.md")).expect("read");
    f.save("notes/a.md").expect("save");
    unrecognised(&f.vault.read(&path("top.md")));
    walks(&f).iter().for_each(unrecognised);
    fs::create_dir(f.root.join(".serat")).expect("again");
    not_found(&f.vault.read(&path("top.md")));
    walks(&f).into_iter().for_each(|w| w.expect("walk"));
}

#[test]
fn a_vault_that_never_had_serat_believes_what_it_finds() {
    let mut f = one_proof(false);
    fs::remove_file(f.root.join("top.md")).expect("delete");
    for swapped in [false, true] {
        if swapped {
            other_identity(&mut f);
        }
        not_found(&f.vault.read(&path("top.md")));
        walks(&f).into_iter().for_each(|w| w.expect("walk"));
    }
}

#[test]
fn without_an_identity_serat_seen_once_is_asked_for() {
    for at_the_opening in [true, false] {
        let mut f = Fixture::new();
        if at_the_opening {
            fs::create_dir(f.root.join(".serat")).expect("fixture");
        }
        f.vault = Vault::open(&f.root).expect("open").without_identity();
        walks(&f).into_iter().for_each(|w| w.expect("walk"));
        if !at_the_opening {
            // The index makes it after the opening, and a walk finds it.
            fs::create_dir(f.root.join(".serat")).expect("the index");
            walks(&f).into_iter().for_each(|w| w.expect("walk"));
        }
        let away = f.empty_in_place();
        walks(&f).iter().for_each(unrecognised);
        unrecognised(&f.vault.read(&path("top.md")));
        f.back(&away);
    }
}

#[test]
fn a_token_attempt_that_finds_serat_is_remembered() {
    let f = Fixture::new();
    let keeper = f.vault.keep_folder_token();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f.tokens(&f.root).is_empty() {
        assert!(std::time::Instant::now() < until, "no token");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(keeper);
    f.vault.with_one_proof();
    let away = f.empty_in_place();
    walks(&f).iter().for_each(unrecognised);
    f.back(&away);
}

#[test]
fn a_vault_with_its_proofs_is_not_asked_for_serat() {
    let mut f = Fixture::new();
    fs::create_dir(f.root.join(".serat")).expect("fixture");
    f.vault = Vault::open(&f.root).expect("open");
    fs::remove_dir(f.root.join(".serat")).expect("delete");
    fs::remove_file(f.root.join("top.md")).expect("delete");
    // A look would now answer that the folder is not recognised.
    not_found(&f.vault.read(&path("top.md")));
    walks(&f).into_iter().for_each(|w| w.expect("walk"));
}

#[test]
fn a_read_of_a_note_that_is_really_gone_is_still_not_found() {
    let f = Fixture::new();
    fs::remove_file(f.root.join("top.md")).expect("delete");
    for (what, answer) in reads(&f, "top.md") {
        assert!(
            matches!(answer, Err(VaultError::NotFound { .. })),
            "{what}: {answer:?}"
        );
    }
}

/// *Keep mine* and the external diff read the note first: a stranger's note of the same
/// name must be neither.
#[test]
fn a_strangers_note_is_not_read_as_the_open_one() {
    let f = Fixture::new();
    let away = f.empty_in_place();
    fs::write(f.root.join("top.md"), "stranger\n").expect("stranger");
    let at = path("top.md");
    for (what, answer) in [
        ("read", f.vault.read(&at).map(drop)),
        ("read_hydrating", f.vault.read_hydrating(&at).map(drop)),
        (
            "diff_against_disk",
            f.vault
                .diff_against_disk(&at, hash_bytes(b"old\n"), "old\n")
                .map(drop),
        ),
    ] {
        assert!(
            matches!(
                answer,
                Err(VaultError::VaultFolder {
                    problem: FolderProblem::NotRecognised,
                    ..
                })
            ),
            "{what}: {answer:?}"
        );
    }
    f.back(&away);
    assert_eq!(f.vault.read(&at).expect("back").bytes, b"old\n");
}

/// An ignored path is answered to the index as gone, which removes its row.
#[test]
fn an_ignored_path_is_not_gone_while_the_folder_is() {
    let f = Fixture::new();
    fs::write(f.root.join(crate::ignore::IGNORE_FILE), "top.md\n").expect("ignore file");
    let vault = Vault::open(&f.root).expect("open");
    assert!(matches!(
        vault.load(&path("top.md")),
        Err(VaultError::NotFound { .. })
    ));
    f.away();
    let answer = vault.load(&path("top.md"));
    assert!(
        matches!(answer, Err(VaultError::VaultFolder { .. })),
        "{answer:?}"
    );
}

/// The temporary file goes away with the folder: a stand-in where the rename would
/// look, so that only the check can refuse it.
fn stand_in_temporaries(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).expect("away").flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".serat-tmp-") {
            fs::copy(entry.path(), to.join(name)).expect("copy");
        }
    }
}

/// The drive goes after the first check, when the temporary file is written: for a
/// note in the root both it and the rename would succeed in the empty folder.
#[test]
fn a_folder_swapped_before_the_rename_gets_neither_note_nor_temporary_file() {
    for note in NOTES {
        for whole in [false, true] {
            let f = Fixture::new();
            let away = f.dir.path().join("away");
            let swap = || {
                fs::rename(&f.root, &away).expect("move");
                fs::create_dir_all(f.root.join("notes")).expect("other");
                stand_in_temporaries(&away, &f.root);
                stand_in_temporaries(&away.join("notes"), &f.root.join("notes"));
            };
            let answer = if whole {
                f.vault
                    .write_atomic_hooked(&path(note), b"new\n", None, swap)
            } else {
                // The swap comes after the re-hash, which reads the real note.
                f.vault.write_patch_hooked(
                    &path(note),
                    hash_bytes(b"old\n"),
                    &[edit()],
                    || {},
                    swap,
                )
            };
            assert_eq!(said(answer), NOT_RECOGNISED, "{note} {whole}");
            assert!(is_empty(&f.root.join("notes")), "{note} {whole}");
            assert_eq!(fs::read_dir(&f.root).expect("other").count(), 1);
            assert_eq!(fs::read(away.join(note)).expect("kept"), b"old\n");
        }
    }
}

#[test]
fn the_gitignore_offer_asks_again_before_its_rename() {
    let f = Fixture::new();
    let answer = f.vault.append_gitignore_hooked(|_| {
        let away = f.empty_in_place();
        stand_in_temporaries(&away, &f.root);
    });
    assert_eq!(said(answer), NOT_RECOGNISED);
    assert!(is_empty(&f.root));
}

#[test]
fn prefs_and_history_ask_again_before_their_rename() {
    for history in [false, true] {
        let f = Fixture::new();
        let mut swapped = false;
        let update = |_: Option<&[u8]>| {
            if !swapped {
                swapped = true;
                f.empty_in_place();
                fs::create_dir(f.root.join(".serat")).expect("other");
            }
            Some(b"{}".to_vec())
        };
        let answer = if history {
            f.vault.update_history(update)
        } else {
            f.vault.update_prefs(update)
        };
        assert_eq!(said(answer), NOT_RECOGNISED);
        assert!(is_empty(&f.root.join(".serat")));
    }
}

#[test]
fn only_folders_below_the_root_are_made() {
    let dir = tempfile::tempdir().expect("fixture");
    let root = dir.path().join("gone");
    let err = create_below(&root, &root.join("a/b")).expect_err("no root");
    assert_eq!(err.kind(), ErrorKind::NotFound);
    assert!(!root.exists());
    create_below(&root, &root).expect("nothing to make");
    assert!(!root.exists());
}

#[test]
fn a_vault_without_an_identity_asks_only_for_a_folder() {
    let mut f = Fixture::new();
    f.vault = f.vault.clone().without_identity();
    f.empty_in_place();
    f.new_note("new.md").expect("cannot tell");
    fs::remove_dir_all(&f.root).expect("gone");
    assert_eq!(said(f.new_note("other.md")), NOT_THERE);
}

/// #405: at the first open of a vault the index lock makes `.serat/` while prefs or
/// history are about to.
#[test]
fn serat_made_by_another_thread_between_the_look_and_the_creation_is_a_success() {
    let dir = tempfile::tempdir().expect("fixture");
    let serat = dir.path().join(".serat");
    let made = serat_dir_with(&serat, || fs::create_dir(&serat).expect("the other thread"));
    assert!(!made.expect("there"), "this call did not make it");

    // Only a real folder: a link or a file that appeared there is not one.
    let file = dir.path().join("file");
    serat_dir_with(&file, || fs::write(&file, "x").expect("a file")).expect_err("a file");
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        serat_dir_with(&link, || {
            std::os::unix::fs::symlink(&serat, &link).expect("a link");
        })
        .expect_err("a link");
    }
}

#[test]
fn a_file_at_serat_is_not_a_folder_that_is_missing() {
    let dir = tempfile::tempdir().expect("fixture");
    let serat = dir.path().join(".serat");
    fs::write(&serat, "x").expect("a file");
    let err = serat_dir_with(&serat, || {}).expect_err("a file");
    assert_eq!(err.kind(), ErrorKind::NotADirectory);
}

/// Looking under a file says `NotADirectory` on Linux and `NotFound` on Windows: the
/// check must answer the same for both.
#[test]
fn both_answers_for_a_path_under_a_file_say_not_there() {
    for kind in [ErrorKind::NotFound, ErrorKind::NotADirectory] {
        assert!(not_there(&kind.into()), "{kind:?}");
    }
    for kind in [ErrorKind::PermissionDenied, ErrorKind::Other] {
        assert!(!not_there(&kind.into()), "{kind:?}");
    }
}

// --- The token. ---

/// A keeper whose steps are reported, with `at` run at each.
fn keep(f: &Fixture, at: impl Fn(Step) + Send + 'static) -> (TokenKeeper, Receiver<Step>) {
    let (tx, rx): (Sender<Step>, _) = channel();
    let keeper = f.vault.keep_folder_token_with(Duration::ZERO, move |step| {
        at(step);
        let _ = tx.send(step);
    });
    (keeper, rx)
}

fn idle(steps: &Receiver<Step>) {
    while steps
        .recv_timeout(Duration::from_secs(20))
        .expect("the token's thread")
        != Step::Waiting
    {}
}

/// Put a folder of another identity at the root, holding what `from` holds of
/// `.serat/`: a drive that came back under another device number.
fn another_identity(f: &Fixture, with_token: bool) -> PathBuf {
    let away = f.away();
    fs::create_dir_all(f.root.join("notes")).expect("other");
    for note in NOTES {
        fs::write(f.root.join(note), "old\n").expect("other");
    }
    if with_token {
        fs::create_dir(f.root.join(".serat")).expect("other");
        for name in f.tokens(&away) {
            fs::write(f.root.join(".serat").join(name), "").expect("other");
        }
    }
    away
}

#[test]
fn another_identity_with_the_token_is_the_vault_from_then_on() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    assert_eq!(f.tokens(&f.root).len(), 1);
    another_identity(&f, true);
    f.save("top.md").expect("save");
    idle(&steps);
    // The identity is accepted: losing the token changes nothing now.
    fs::remove_dir_all(f.root.join(".serat")).expect("delete");
    f.save("top.md").expect("save");
    f.new_note("notes/new.md").expect("new");
    drop(keeper);
}

#[test]
fn another_identity_without_the_token_is_refused_until_the_first_returns() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let away = another_identity(&f, false);
    assert_eq!(said(f.save("top.md")), NOT_RECOGNISED);
    f.back(&away);
    f.save("top.md").expect("back");
    drop(keeper);
}

#[test]
fn a_deleted_serat_folder_gets_a_new_token_at_the_next_save() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let first = f.tokens(&f.root);
    fs::remove_dir_all(f.root.join(".serat")).expect("delete");
    f.save("top.md").expect("the first identity needs no token");
    idle(&steps);
    let second = f.tokens(&f.root);
    assert_eq!(second.len(), 1);
    assert_ne!(first, second);
    another_identity(&f, true);
    f.save("top.md").expect("save");
    drop(keeper);
}

/// A vault whose token cannot be written has one proof. Serat cannot tell then, and
/// a later attempt that finds another folder changes nothing.
#[test]
fn a_token_that_cannot_be_written_never_turns_a_yes_into_a_no() {
    let f = Fixture::new();
    fs::write(f.root.join(".serat"), "a file").expect("in the way");
    let (keeper, steps) = keep(&f, |_| {});
    let mut seen = Vec::new();
    while !seen.contains(&Step::Waiting) {
        seen.push(steps.recv_timeout(Duration::from_secs(20)).expect("a step"));
    }
    // It stops at the folder. What a create under a file answers differs: Windows says
    // "path not found", which reads as a folder that moved and not as one that cannot
    // be written.
    assert!(!seen.contains(&Step::File), "{seen:?}");
    another_identity(&f, false);
    f.save("top.md").expect("cannot tell");
    idle(&steps);
    f.save("top.md").expect("still cannot tell");
    f.new_note("notes/new.md").expect("new");
    drop(keeper);
}

/// The drive goes during an attempt: the empty folder must not come to vouch for
/// itself, nor may its failure there count against the vault.
#[test]
fn a_folder_swapped_during_an_attempt_vouches_for_nothing() {
    for (swap_at, swap_back) in [(Step::File, false), (Step::Look, false), (Step::File, true)] {
        let f = Fixture::new();
        let (root, away) = (f.root.clone(), f.dir.path().join("away"));
        let (moved, at_away) = (root.clone(), away.clone());
        let done = std::sync::atomic::AtomicBool::new(false);
        let (keeper, steps) = keep(&f, move |step| {
            use std::sync::atomic::Ordering::SeqCst;
            if step == swap_at && !done.swap(true, SeqCst) {
                fs::rename(&moved, &at_away).expect("move");
                fs::create_dir_all(moved.join(".serat")).expect("empty");
            } else if swap_back && step == Step::Look && at_away.exists() {
                fs::remove_dir_all(&moved).expect("empty");
                fs::rename(&at_away, &moved).expect("return");
            }
        });
        idle(&steps);
        if swap_back {
            // Another empty folder, after the vault returned.
            fs::rename(&root, &away).expect("move");
            fs::create_dir(&root).expect("empty");
        }
        assert_eq!(said(f.save("new.md")), NOT_RECOGNISED, "{swap_at:?}");
        assert_eq!(
            said(f.new_note("new.md")),
            NOT_RECOGNISED,
            "{swap_at:?} {swap_back}"
        );
        fs::remove_dir_all(&root).expect("empty");
        fs::rename(&away, &root).expect("return");
        f.save("top.md").expect("back");
        idle(&steps);
        assert!(!f.tokens(&root).is_empty(), "{swap_at:?} {swap_back}");
        drop(keeper);
    }
}

/// The pause holds after every look, not only until it has passed once.
#[test]
fn saves_after_the_pause_look_for_the_token_once() {
    let f = Fixture::new();
    let pause = Duration::from_secs(2);
    let (tx, steps) = channel();
    let keeper = f.vault.keep_folder_token_with(pause, move |step| {
        let _ = tx.send(step);
    });
    idle(&steps);
    std::thread::sleep(pause + Duration::from_millis(200));
    for _ in 0..10 {
        f.save("top.md").expect("save");
        std::thread::sleep(Duration::from_millis(30));
    }
    let looks = steps.try_iter().filter(|&s| s == Step::Waiting).count();
    // One; more only if the machine took the whole pause for these saves.
    assert!((1..=3).contains(&looks), "{looks} looks for ten saves");
    drop(keeper);
}

/// Once a token is written there are two proofs again.
#[test]
fn a_later_success_ends_the_one_proof() {
    let f = Fixture::new();
    fs::write(f.root.join(".serat"), "a file").expect("in the way");
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    fs::remove_file(f.root.join(".serat")).expect("out of the way");
    f.save("top.md").expect("save");
    idle(&steps);
    assert_eq!(f.tokens(&f.root).len(), 1);
    another_identity(&f, false);
    assert_eq!(said(f.save("top.md")), NOT_RECOGNISED);
    drop(keeper);
}

/// A mount point that cannot be written, as one owned by root: what fails there says
/// nothing about the vault.
#[test]
fn a_write_that_fails_in_another_folder_does_not_leave_one_proof() {
    let f = Fixture::new();
    let (root, away) = (f.root.clone(), f.dir.path().join("away"));
    let (keeper, steps) = keep(&f, move |step| {
        if step == Step::Directory && !away.exists() {
            fs::rename(&root, &away).expect("move");
            fs::create_dir(&root).expect("mount point");
            fs::write(root.join(".serat"), "a file").expect("in the way");
        }
    });
    idle(&steps);
    assert_eq!(said(f.new_note("new.md")), NOT_RECOGNISED);
    drop(keeper);
}

#[test]
fn closing_removes_the_token() {
    let f = Fixture::new();
    let (mut keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let thread = keeper.thread.take().expect("thread");
    drop(keeper);
    thread.join().expect("ends");
    assert!(f.tokens(&f.root).is_empty());
}

#[test]
fn closing_does_not_wait_for_an_attempt_that_hangs_and_it_makes_nothing_more() {
    let f = Fixture::new();
    let (release, held) = channel::<()>();
    let held = Mutex::new(held);
    let (mut keeper, steps) = keep(&f, move |step| {
        if step == Step::File {
            let _ = held.lock().map(|held| held.recv());
        }
    });
    assert_eq!(
        steps.recv_timeout(Duration::from_secs(20)),
        Ok(Step::Directory)
    );
    f.save("top.md").expect("a save does not wait");
    let thread = keeper.thread.take().expect("thread");
    drop(keeper);
    release.send(()).expect("release");
    thread.join().expect("ends");
    assert!(f.tokens(&f.root).is_empty());
}

#[test]
fn only_old_empty_token_files_in_a_real_serat_folder_are_removed() {
    let f = Fixture::new();
    let serat = f.root.join(".serat");
    fs::create_dir(&serat).expect("serat");
    let hex = "0123456789abcdef0123456789abcdef";
    let old = SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    let put = |name: &str, text: &str, at: SystemTime| {
        fs::write(serat.join(name), text).expect("write");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(serat.join(name))
            .expect("open");
        file.set_modified(at).expect("age");
    };
    let gone = format!("session-{hex}");
    let kept = [
        (format!("session-{}", "1".repeat(32)), "", SystemTime::now()),
        (format!("session-{}", "2".repeat(32)), "text", old),
        (format!("session-{}", "3".repeat(31)), "", old),
        (format!("session-{}", "A".repeat(32)), "", old),
    ];
    put(&gone, "", old);
    for (name, text, at) in &kept {
        put(name, text, *at);
    }
    f.vault.remove_stale_tokens();
    assert!(!serat.join(&gone).exists());
    for (name, ..) in &kept {
        assert!(serat.join(name).exists(), "{name}");
    }

    #[cfg(unix)]
    {
        let outside = f.dir.path().join("outside");
        fs::rename(&serat, &outside).expect("move");
        std::os::unix::fs::symlink(&outside, &serat).expect("link");
        fs::rename(outside.join(&kept[1].0), outside.join(&gone)).expect("rename");
        fs::write(outside.join(&gone), "").expect("empty");
        fs::OpenOptions::new()
            .write(true)
            .open(outside.join(&gone))
            .and_then(|file| file.set_modified(old))
            .expect("age");
        f.vault.remove_stale_tokens();
        assert!(outside.join(&gone).exists());
    }
}

// --- The answer for a folder that was lost. ---

fn answer(problem: Option<FolderProblem>, token: TokenLook, f: &Fixture) -> FolderAnswer {
    FolderAnswer {
        problem,
        identity: crate::FileIdentity::look(&f.root).ok(),
        token,
    }
}

fn no_answer(asked: &Result<FolderAnswer, VaultError>) {
    assert!(matches!(asked, Err(VaultError::Io { .. })), "{asked:?}");
}

fn unreadable(found: &mut std::io::Result<bool>) {
    *found = Err(ErrorKind::PermissionDenied.into());
}

#[test]
fn the_answer_says_what_the_look_for_the_token_found() {
    for other in [false, true] {
        let mut f = Fixture::new();
        let (keeper, steps) = keep(&f, |_| {});
        idle(&steps);
        let token = f.root.join(".serat").join(&f.tokens(&f.root)[0]);
        if other {
            other_identity(&mut f);
        }
        let asked = f.vault.ask_folder_with(unreadable);
        if other {
            no_answer(&asked);
        } else {
            let expected = answer(None, TokenLook::CouldNotLook, &f);
            assert_eq!(asked.expect("asked"), expected);
        }

        fs::remove_file(&token).expect("gone");
        let problem = other.then_some(FolderProblem::NotRecognised);
        let expected = answer(problem, TokenLook::NotFound, &f);
        assert_eq!(f.vault.ask_folder().expect("asked"), expected, "{other}");

        fs::write(&token, "").expect("back");
        let expected = answer(None, TokenLook::Found, &f);
        assert_eq!(f.vault.ask_folder().expect("asked"), expected, "{other}");
        // A new identity that holds the token counts from then on.
        fs::remove_file(&token).expect("gone");
        f.vault.check_folder("").expect("counts");
        drop(keeper);
    }
}

#[test]
fn a_session_without_a_token_finds_none() {
    let mut f = Fixture::new();
    let expected = answer(None, TokenLook::NotFound, &f);
    assert_eq!(f.vault.ask_folder().expect("asked"), expected);

    let away = f.empty_in_place();
    let expected = answer(Some(FolderProblem::NotRecognised), TokenLook::NotFound, &f);
    assert_eq!(f.vault.ask_folder().expect("asked"), expected);
    fs::remove_dir(&f.root).expect("no folder");
    let expected = answer(Some(FolderProblem::Missing), TokenLook::NotFound, &f);
    assert_eq!(f.vault.ask_folder().expect("asked"), expected);
    f.back(&away);

    f.vault.identity = None;
    let expected = answer(None, TokenLook::NotFound, &f);
    assert_eq!(f.vault.ask_folder().expect("asked"), expected);
}

#[test]
fn a_folder_that_changes_during_the_look_gives_no_answer() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let mut away = None;
    no_answer(&f.vault.ask_folder_with(|_| away = Some(f.empty_in_place())));
    let away = away.expect("swapped");
    f.back(&away);
    no_answer(&f.vault.ask_folder_with(|_| {
        f.away();
    }));
    drop(keeper);
}

#[test]
fn a_wake_writes_a_token_that_is_gone() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let token = f.tokens(&f.root).remove(0);
    fs::remove_file(f.root.join(".serat").join(token)).expect("gone");
    keeper.wake();
    idle(&steps);
    assert_eq!(f.tokens(&f.root).len(), 1);
    drop(keeper);
}

// --- Asked before a walk, and three details of the witness. ---

#[test]
fn a_folder_back_after_the_root_was_listed_gives_no_empty_walk() {
    let f = Fixture::new();
    for metadata in [false, true] {
        let away = f.empty_in_place();
        let mut back = false;
        let on_dir = |_: &str, _: Vec<serat_core::RawEntry>| {
            if !std::mem::replace(&mut back, true) {
                f.back(&away);
            }
        };
        let walked = if metadata {
            f.vault.walk_tree_with_metadata("", on_dir)
        } else {
            f.vault.walk_tree("", on_dir)
        };
        unrecognised(&walked);
        f.back(&away);
    }
    for dir in [None, Some("notes")] {
        let away = f.empty_in_place();
        // With this folder in the empty one, `walk_dir` gets to its listing.
        fs::create_dir(f.root.join("notes")).expect("empty");
        let (root, from) = (f.root.clone(), away.clone());
        let mut back = false;
        crate::walk::before_directory::set(move |_| {
            if !std::mem::replace(&mut back, true) {
                fs::remove_dir_all(&root).expect("empty");
                fs::rename(&from, &root).expect("return");
            }
        });
        match dir {
            None => unrecognised(&f.vault.walk()),
            Some(dir) => unrecognised(&f.vault.walk_dir(&path(dir))),
        }
        crate::walk::before_directory::set(|_| {});
        f.back(&away);
    }
}

#[cfg(unix)]
#[test]
fn a_link_called_serat_is_no_witness() {
    let f = one_proof(true);
    f.empty_in_place();
    std::os::unix::fs::symlink(f.dir.path(), f.root.join(".serat")).expect("link");
    unrecognised(&f.vault.read(&path("missing.md")));
}

#[test]
fn a_look_for_serat_that_fails_concludes_nothing() {
    let f = one_proof(true);
    f.empty_in_place();
    f.vault.with_a_failing_look_for_serat();
    let read = f.vault.read(&path("missing.md"));
    assert!(matches!(read, Err(VaultError::Io { .. })), "{read:?}");
}

#[test]
fn a_token_attempt_in_another_folder_remembers_no_serat() {
    let mut f = Fixture::new();
    let (root, away) = (f.root.clone(), f.dir.path().join("away"));
    let (from, to) = (root.clone(), away.clone());
    let (keeper, steps) = keep(&f, move |step| {
        if step == Step::Directory && !to.exists() {
            fs::rename(&from, &to).expect("move");
            fs::create_dir(&from).expect("another");
        }
    });
    idle(&steps);
    drop(keeper);
    assert!(
        is_empty(&root),
        "the .serat/ made in the other folder was left"
    );
    f.back(&away);
    other_identity(&mut f);
    f.vault.with_one_proof();
    let read = f.vault.read(&path("missing.md"));
    assert!(matches!(read, Err(VaultError::NotFound { .. })), "{read:?}");
}

#[test]
fn a_folder_back_between_the_two_looks_adopts_nothing() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let away = f.empty_in_place();
    // The identity is the empty folder's, and the token is found in the vault's.
    let point = f.dir.path().join("point");
    f.vault
        .recognise_folder_with(|| {
            fs::rename(&f.root, &point).expect("aside");
            fs::rename(&away, &f.root).expect("return");
        })
        .expect("the token");
    // The very same empty folder stands there again, as a mount point does.
    fs::rename(&f.root, &away).expect("go");
    fs::rename(&point, &f.root).expect("the mount point");
    unrecognised(&f.vault.check_folder(""));
    f.back(&away);
    drop(keeper);
}

/// The tree on screen is not emptied: a rescan over an empty mount point sends nothing.
#[test]
fn a_rescan_of_a_folder_that_is_not_the_vaults_sends_nothing() {
    let f = Fixture::new();
    let sent = std::sync::Arc::new(Mutex::new(0));
    let count = std::sync::Arc::clone(&sent);
    let session = crate::tree::TreeSession::new(move |_| *count.lock().expect("count") += 1);
    session.rescan(&f.vault, "").expect("listed");
    let listed = *sent.lock().expect("count");
    assert!(listed > 0);
    f.empty_in_place();
    unrecognised(&session.rescan(&f.vault, ""));
    assert_eq!(*sent.lock().expect("count"), listed);
}

#[test]
fn a_vault_without_an_identity_reports_its_missing_folder() {
    let mut f = Fixture::new();
    f.vault.identity = None;
    let away = f.away();
    let expected = answer(Some(FolderProblem::Missing), TokenLook::NotFound, &f);
    assert_eq!(f.vault.ask_folder().expect("asked"), expected);
    f.back(&away);
}

// --- Serat does not make its own witness; and the user's word for a folder. ---

#[test]
fn a_folder_without_the_serat_it_had_is_not_the_vaults_return() {
    for identity in [true, false] {
        let mut f = one_proof(true);
        if !identity {
            f.vault.identity = None;
        }
        let away = f.empty_in_place();
        let asked = f.vault.ask_folder().expect("asked");
        assert_eq!(
            asked.problem,
            Some(FolderProblem::NotRecognised),
            "{identity}"
        );
        unrecognised(&f.vault.check_folder_and_witness(""));
        unrecognised(&f.vault.update_prefs(|_| Some(b"{}".to_vec())));
        unrecognised(&f.vault.update_history(|_| Some(b"{}".to_vec())));
        assert_eq!(fs::read_dir(&f.root).expect("folder").count(), 0);

        f.vault.with_a_failing_look_for_serat();
        no_answer(&f.vault.ask_folder());
        f.back(&away);
    }
}

#[test]
fn a_folder_with_its_serat_back_has_returned() {
    let f = one_proof(true);
    let away = f.empty_in_place();
    f.back(&away);
    assert_eq!(f.vault.ask_folder().expect("asked").problem, None);
    f.vault.check_folder_and_witness("").expect("the vault's");
}

#[test]
fn a_vault_that_never_had_serat_makes_one_in_an_empty_folder() {
    let f = one_proof(false);
    f.empty_in_place();
    assert_eq!(f.vault.ask_folder().expect("asked").problem, None);
    f.vault
        .update_prefs(|_| Some(b"{}".to_vec()))
        .expect("made");
    assert!(f.root.join(".serat/prefs.json").is_file());
    // From now on it has had one.
    fs::remove_dir_all(f.root.join(".serat")).expect("gone");
    unrecognised(&f.vault.check_folder_and_witness(""));
}

fn shown(f: &Fixture) -> Option<crate::FileIdentity> {
    f.vault.ask_folder().expect("asked").identity
}

#[test]
fn a_folder_the_user_accepts_is_the_vaults() {
    let mut f = Fixture::new();
    fs::create_dir(f.root.join(".serat")).expect("fixture");
    f.vault = Vault::open(&f.root).expect("open");
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    let away = f.empty_in_place();
    unrecognised(&f.vault.check_folder(""));

    let seen = shown(&f);
    f.vault.accept_folder(seen).expect("accepted");
    assert_eq!(f.vault.identity(), seen);
    f.vault.check_folder_and_witness("").expect("the vault's");
    assert_eq!(f.vault.ask_folder().expect("asked").problem, None);
    f.new_note("new.md").expect("save");
    keeper.wake();
    idle(&steps);
    assert_eq!(f.tokens(&f.root).len(), 1);
    drop(keeper);

    // The first folder counts no more, with its old token and identity.
    assert_eq!(f.tokens(&away).len(), 1);
    let accepted = f.dir.path().join("accepted");
    fs::rename(&f.root, &accepted).expect("away");
    fs::rename(&away, &f.root).expect("the first");
    unrecognised(&f.vault.check_folder(""));
    // The same button accepts it again.
    f.vault.accept_folder(shown(&f)).expect("accepted");
    f.vault.check_folder("").expect("the vault's");
}

#[test]
fn an_accepted_folder_may_get_a_serat_of_its_own() {
    for identity in [true, false] {
        let mut f = one_proof(true);
        if !identity {
            f.vault.identity = None;
        }
        f.empty_in_place();
        unrecognised(&f.vault.check_folder_and_witness(""));
        f.vault.accept_folder(shown(&f)).expect("accepted");
        f.vault
            .update_prefs(|_| Some(b"{}".to_vec()))
            .expect("made");
    }
}

/// The folder that was shown is gone or another one, at the first read and at the
/// second: nothing changes.
#[test]
fn only_the_folder_that_was_shown_is_accepted() {
    for at_second in [false, true] {
        for gone in [false, true] {
            let f = Fixture::new();
            let away = f.empty_in_place();
            let seen = shown(&f);
            let change = || {
                // Made aside, so that it cannot get the shown folder's inode.
                let other = f.dir.path().join("other");
                fs::create_dir(&other).expect("other");
                fs::remove_dir(&f.root).expect("gone");
                if !gone {
                    fs::rename(&other, &f.root).expect("another");
                }
            };
            let accepted = if at_second {
                f.vault.accept_folder_with(seen, change)
            } else {
                change();
                f.vault.accept_folder(seen)
            };
            let expected = if gone {
                FolderProblem::Missing
            } else {
                FolderProblem::NotRecognised
            };
            assert!(
                matches!(&accepted, Err(VaultError::VaultFolder { problem, .. })
                    if *problem == expected),
                "{at_second} {gone}: {accepted:?}"
            );
            f.back(&away);
            f.vault.check_folder("").expect("as before");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_looked_at_is_not_accepted() {
    let f = Fixture::new();
    let away = f.away();
    std::os::unix::fs::symlink(&f.root, &f.root).expect("a loop");
    no_accept(&f.vault.accept_folder(None));
    fs::remove_file(&f.root).expect("gone");
    f.back(&away);
    f.vault.check_folder("").expect("as before");
}

#[cfg(unix)]
fn no_accept(accepted: &Result<(), VaultError>) {
    assert!(
        matches!(accepted, Err(VaultError::Io { .. })),
        "{accepted:?}"
    );
}

#[test]
fn a_token_attempt_that_began_before_an_acceptance_counts_for_nothing() {
    let f = Fixture::new();
    let (reached, at) = channel();
    let (go, wait) = channel::<()>();
    let (reached, wait) = (Mutex::new(Some(reached)), Mutex::new(wait));
    let (keeper, steps) = keep(&f, move |step| {
        if step == Step::Look
            && let Some(reached) = reached.lock().expect("reached").take()
        {
            reached.send(()).expect("send");
            wait.lock().expect("wait").recv().expect("go");
        }
    });
    at.recv_timeout(Duration::from_secs(20)).expect("hangs");
    // The same folder, so that nothing but the acceptance speaks against it.
    f.vault.accept_folder(shown(&f)).expect("accepted");
    go.send(()).expect("go");
    idle(&steps);
    assert_eq!(
        f.vault.ask_folder().expect("asked").token,
        TokenLook::NotFound
    );
    assert!(f.tokens(&f.root).is_empty());
    drop(keeper);
}

/// Opened without an identity the token's thread only waits; once the user accepts a
/// folder that gives one, the wake writes the token.
#[test]
fn a_vault_without_an_identity_gets_its_token_after_an_acceptance() {
    let mut f = Fixture::new();
    f.vault.identity = None;
    fs::create_dir(f.root.join(".serat")).expect("fixture");
    let old = f
        .root
        .join(".serat/session-00000000000000000000000000000000");
    let file = fs::File::create(&old).expect("an old token");
    file.set_modified(SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60))
        .expect("aged");
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    // The save wakes the thread. A wake() as well could make two passes, and the next
    // idle() would return on the second one's step, before the token is written.
    f.save("top.md").expect("save");
    idle(&steps);
    assert_eq!(
        f.tokens(&f.root).len(),
        1,
        "written, or the old one removed"
    );
    assert!(old.is_file());

    fs::remove_file(&old).expect("gone");
    let seen = crate::FileIdentity::look(&f.root).ok();
    f.vault.accept_folder(seen).expect("accepted");
    keeper.wake();
    idle(&steps);
    assert_eq!(f.tokens(&f.root).len(), 1, "the token");
    // Recognised by it under another identity, as a drive that returns may be.
    // The thread is kept, idle: once dropped it removes its token in its own time,
    // which can be during the copy.
    let away = another_identity(&f, true);
    f.vault.check_folder("").expect("by the token");
    f.back(&away);
    drop(keeper);
}

/// Nothing of the folder before counts once the user has accepted another: not its
/// token, not an identity it took on, and not the word of a vault with one proof.
#[test]
fn an_acceptance_forgets_the_proofs_of_the_folder_before() {
    let f = Fixture::new();
    let (keeper, steps) = keep(&f, |_| {});
    idle(&steps);
    // The vault comes back as another folder with its token, which is adopted.
    let copy = f.dir.path().join("copy");
    fs::create_dir(&copy).expect("copy");
    let away = f.away();
    for entry in fs::read_dir(&away).expect("list") {
        let entry = entry.expect("entry");
        fs::rename(entry.path(), copy.join(entry.file_name())).expect("move");
    }
    fs::rename(&copy, &f.root).expect("back");
    f.vault.check_folder("").expect("by its token");
    let back = f.empty_in_place();
    f.vault.accept_folder(shown(&f)).expect("accepted");
    // No new token yet: the old one is the last that was written.
    let accepted = f.dir.path().join("accepted");
    fs::rename(&f.root, &accepted).expect("away");
    fs::rename(&back, &f.root).expect("the first");
    unrecognised(&f.vault.check_folder(""));
    for entry in f.tokens(&f.root) {
        fs::remove_file(f.root.join(".serat").join(entry)).expect("token");
    }
    unrecognised(&f.vault.check_folder(""));
    drop(keeper);
}

#[test]
fn an_accepted_folder_has_a_proof_and_has_had_no_serat() {
    let f = one_proof(true);
    f.empty_in_place();
    f.vault.accept_folder(shown(&f)).expect("accepted");
    let another = || {
        let other = f.dir.path().join("another");
        fs::create_dir(&other).expect("other");
        fs::remove_dir(&f.root).expect("gone");
        fs::rename(&other, &f.root).expect("another");
    };
    another();
    unrecognised(&f.vault.check_folder(""));
    f.vault.with_one_proof();
    f.vault.check_folder_and_witness("").expect("never had one");
}

#[test]
fn no_identity_is_accepted_only_of_a_folder_without_one() {
    let f = Fixture::new();
    f.empty_in_place();
    unrecognised(&f.vault.accept_folder(None));
}

#[test]
fn a_failed_attempt_that_began_before_an_acceptance_counts_for_nothing() {
    let f = Fixture::new();
    let (vault, root) = (f.vault.clone(), f.root.clone());
    let (keeper, steps) = keep(&f, move |step| {
        if step == Step::Directory {
            let seen = vault.ask_folder().expect("asked").identity;
            vault.accept_folder(seen).expect("accepted");
            fs::write(root.join(".serat"), b"").expect("no folder");
        }
    });
    idle(&steps);
    f.empty_in_place();
    unrecognised(&f.vault.check_folder(""));
    drop(keeper);
}
