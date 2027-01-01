//! The vault folder going away and coming back under an open vault (task #399;
//! NFR-REL-01, FR-VLT-04, FR-VLT-01, NFR-USE-02; architecture.md §3.4, *When the vault
//! folder goes away while the vault is open*, rules 2, 3, 4 and 6; ADR-0015).
//!
//! No domain logic: whether the folder is the vault's is
//! [`Vault::check_folder`](serat_vault::Vault::check_folder)'s answer. This module asks it
//! once a second and carries out what follows.
//!
//! Two threads, because a stat on a dead network share can hang. The **prober** does the
//! asking, one check at a time. The **watch** waits for the answer, says `not_answering`
//! when none has come in time, and acts, without reading the vault itself. Neither is
//! ever joined, so a close does not wait for a check that hangs.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use serat_core::{FolderProblem, VaultError};
use serat_vault::{FileIdentity, Vault};

use crate::editor::Editor;
use crate::index::{DetachedWriters, SeratIndexOpen, index_dir_for};
use crate::ipc::{IndexState, VaultFolderProblem};
use crate::state::{Publisher, Rebuild, RestartParts, restart_index};
use crate::tree_stream::TreeFeed;

/// How often the folder is asked about (rule 2).
pub(crate) const EVERY: Duration = Duration::from_secs(1);
/// How long a check may take before the state is *not answering* (rule 2).
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// What is said when the check does not answer.
pub(crate) const NOT_ANSWERING: &str = "the vault folder is not answering";

/// A test's stand-in for what the disk does, run on the prober before each check.
pub(crate) type ProbeHook = Arc<dyn Fn() + Send + Sync>;

/// What one check found. `None`: the folder may be taken for the vault's.
struct Answer {
    no: Option<FolderProblem>,
    /// The check itself failed, so nothing is concluded from it.
    unknown: bool,
    identity: Option<FileIdentity>,
}

/// What the watch acts on. Weak, so that it keeps nothing of a closed vault alive.
pub(crate) struct Parts {
    pub(crate) vault: Weak<Vault>,
    pub(crate) publisher: Weak<Publisher>,
    pub(crate) editor: Weak<Editor>,
    pub(crate) tree: Weak<TreeFeed>,
    pub(crate) restart: Box<dyn Fn() -> Option<RestartParts> + Send>,
    pub(crate) slot: Weak<Mutex<Option<serat_index::IndexHandle>>>,
    pub(crate) detached: Arc<DetachedWriters>,
    /// A test's stand-in for a drive that does not let an index handle go.
    pub(crate) before_drop: Option<ProbeHook>,
}

/// The open vault's end of the watch. Dropping it ends both threads.
#[derive(Debug)]
pub(crate) struct FolderWatch {
    /// Dropping it is what ends the watch.
    kick: Sender<()>,
    identity: Arc<Mutex<Option<FileIdentity>>>,
}

impl FolderWatch {
    /// Start watching the folder of `parts.vault`.
    pub(crate) fn spawn(
        parts: Parts,
        identity: Option<FileIdentity>,
        (every, answer_within): (Duration, Duration),
        hook: Option<ProbeHook>,
    ) -> std::io::Result<Self> {
        let (kick, kicked) = channel();
        let (ask, asked) = channel::<()>();
        let (tell, answers) = channel();
        let vault = Weak::clone(&parts.vault);
        std::thread::Builder::new()
            .name("serat-folder-probe".to_owned())
            .spawn(move || probe(&vault, &asked, &tell, hook.as_ref()))?;
        let identity = Arc::new(Mutex::new(identity));
        let watch = Watch {
            parts,
            identity: Arc::clone(&identity),
            lost: None,
            seen: 0,
            seen_identity: None,
        };
        std::thread::Builder::new()
            .name("serat-folder-watch".to_owned())
            .spawn(move || watch.run(&kicked, &ask, &answers, every, answer_within))?;
        Ok(Self { kick, identity })
    }

    /// Check now, not at the next turn: *Try again* was pressed.
    pub(crate) fn check_now(&self) {
        let _ = self.kick.send(());
    }

    /// The identity that counts now: the opening's, or the one the folder came back with.
    pub(crate) fn identity(&self) -> Option<FileIdentity> {
        *self.identity.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn probe(
    vault: &Weak<Vault>,
    asked: &Receiver<()>,
    tell: &Sender<Answer>,
    hook: Option<&ProbeHook>,
) {
    while asked.recv().is_ok() {
        if let Some(hook) = hook {
            hook();
        }
        let Some(vault) = vault.upgrade() else {
            return;
        };
        let checked = vault.check_folder("");
        let (no, unknown) = match checked {
            Ok(()) => (None, false),
            Err(VaultError::VaultFolder { problem, .. }) => (Some(problem), false),
            Err(_) => (None, true),
        };
        let answer = Answer {
            no,
            unknown,
            identity: FileIdentity::of_dir(vault.root()),
        };
        drop(vault);
        if tell.send(answer).is_err() {
            return;
        }
    }
}

struct Watch {
    parts: Parts,
    identity: Arc<Mutex<Option<FileIdentity>>>,
    /// What is said of the folder, while it is lost.
    lost: Option<VaultFolderProblem>,
    /// [`VaultFolderProblem::NotRecognised`]'s number, and the folder it was counted for.
    seen: u32,
    seen_identity: Option<FileIdentity>,
}

impl Watch {
    fn run(
        mut self,
        kicked: &Receiver<()>,
        ask: &Sender<()>,
        answers: &Receiver<Answer>,
        every: Duration,
        answer_within: Duration,
    ) {
        loop {
            match kicked.recv_timeout(every) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if ask.send(()).is_err() {
                return;
            }
            let answer = match answers.recv_timeout(answer_within) {
                Ok(answer) => answer,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    self.lose(VaultFolderProblem::NotAnswering);
                    // No second check is started beside the one that hangs.
                    loop {
                        match answers.recv_timeout(every) {
                            Ok(answer) => break answer,
                            Err(RecvTimeoutError::Disconnected) => return,
                            Err(RecvTimeoutError::Timeout) => {}
                        }
                        while match kicked.try_recv() {
                            Ok(()) => true,
                            Err(TryRecvError::Empty) => false,
                            Err(TryRecvError::Disconnected) => return,
                        } {}
                        self.hold_closed();
                    }
                }
            };
            match answer.no {
                Some(FolderProblem::Missing) => {
                    // Found again after none counts as another.
                    self.seen_identity = None;
                    self.lose(VaultFolderProblem::Missing);
                }
                Some(FolderProblem::NotRecognised) => {
                    if !matches!(self.lost, Some(VaultFolderProblem::NotRecognised { .. }))
                        || self.seen_identity != answer.identity
                    {
                        self.seen += 1;
                        self.seen_identity = answer.identity;
                    }
                    self.lose(VaultFolderProblem::NotRecognised { seen: self.seen });
                }
                None if answer.unknown => {}
                None if self.lost.is_some() => self.come_back(answer.identity),
                None => {}
            }
            self.hold_closed();
        }
    }

    /// Rule 3: suspend search, pause extraction, take the handle and drop it, publish
    /// `Unavailable`. Nothing here writes to the folder, which may not be ours.
    fn lose(&mut self, problem: VaultFolderProblem) {
        if self.lost == Some(problem) {
            return;
        }
        let first = self.lost.is_none();
        self.lost = Some(problem);
        let Some(publisher) = self.parts.publisher.upgrade() else {
            return;
        };
        if first && let Some(editor) = self.parts.editor.upgrade() {
            editor.folder_lost();
        }
        // Before the index goes: from now on nothing starts a rebuild or a try.
        publisher.set_vault_folder(Some(problem));
        self.hold_closed();
    }

    /// While the folder is lost there is no index: whatever an opening or a rebuild that
    /// was under way has put back since goes too, and `Unavailable` is said again.
    fn hold_closed(&self) {
        let Some(problem) = self.lost else {
            return;
        };
        let (Some(publisher), Some(vault), Some(parts)) = (
            self.parts.publisher.upgrade(),
            self.parts.vault.upgrade(),
            (self.parts.restart)(),
        ) else {
            return;
        };
        if publisher.is_retired() {
            return;
        }
        parts.search.suspend();
        // The queue that ran when the folder went may print "unable to open database
        // file" until this is reached: it is the old queue ending. None starts before a
        // new index is open, because a queue needs the handle in the slot.
        parts.extraction.pause_aside();
        let handle = self
            .parts
            .slot
            .upgrade()
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(handle) = handle {
            drop_aside(handle, &self.parts, &vault);
        }
        if !matches!(publisher.status().state, IndexState::Unavailable { .. }) {
            let message = match problem {
                VaultFolderProblem::Missing => FolderProblem::Missing.to_string(),
                VaultFolderProblem::NotAnswering => NOT_ANSWERING.to_owned(),
                VaultFolderProblem::NotRecognised { .. } => {
                    FolderProblem::NotRecognised.to_string()
                }
            };
            publisher.clear_extraction();
            publisher.publish(IndexState::Unavailable {
                message,
                path: index_dir_for(vault.root()).display().to_string(),
            });
        }
    }

    /// Rule 4, once for each return.
    fn come_back(&mut self, seen: Option<FileIdentity>) {
        let (Some(publisher), Some(parts)) =
            (self.parts.publisher.upgrade(), (self.parts.restart)())
        else {
            return;
        };
        if publisher.is_retired() {
            return;
        }
        let (before, identity) = {
            let mut known = self.identity.lock().unwrap_or_else(PoisonError::into_inner);
            let before = *known;
            // One that cannot be read now leaves the one that counted.
            *known = seen.or(before);
            (before, *known)
        };
        // serat-vault does not say whether the token was found, so the marks of the loss
        // stay on unless the identity itself shows it (rules 4 and 5).
        let opening = self.parts.vault.upgrade().and_then(|v| v.identity());
        if let Some(editor) = self.parts.editor.upgrade() {
            editor.folder_back(token_shown(opening, before, seen));
        }
        self.lost = None;
        publisher.set_vault_folder(None);
        // Starts the new watch, after which the vault thread compares the tree, the index
        // and the open notes; then the index.
        // A dropped handle that has not finished holds the index: waited for, as at an
        // opening.
        let vault = self.parts.vault.upgrade();
        let earlier = vault.and_then(|v| self.parts.detached.live(v.identity()));
        restart_index(&parts, SeratIndexOpen::default(), identity, earlier);
        if let Some(tree) = self.parts.tree.upgrade() {
            tree.folder_back();
        }
    }
}

/// Whether the identity `seen` on a return shows that the session token was found there:
/// serat-vault does not say it, and only a token vouches for an identity not known before.
/// One that cannot be read shows nothing, and without one at the opening there is no token.
fn token_shown(
    opening: Option<FileIdentity>,
    before: Option<FileIdentity>,
    seen: Option<FileIdentity>,
) -> bool {
    opening.is_some() && seen.is_some() && seen != before && seen != opening
}

/// Drop the handle on a thread of its own, and not `close()` it: a close writes, and the
/// folder may not be ours. The index is then marked unclean, and the check after the next
/// opening looks at it. A drop that hangs makes that opening wait, as any detached writer
/// does.
fn drop_aside(handle: serat_index::IndexHandle, parts: &Parts, vault: &Vault) {
    let registered = Rebuild::register(&parts.detached, vault);
    let before_drop = parts.before_drop.clone();
    let spawned = std::thread::Builder::new()
        .name("serat-index-drop".to_owned())
        .spawn(move || {
            if let Some(hook) = before_drop {
                hook();
            }
            drop(handle);
            drop(registered);
        });
    if let Err(err) = spawned {
        eprintln!("serat: the index was let go on the watch's own thread: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_identity_not_known_before_shows_the_token() {
        let dirs = [
            tempfile::tempdir().expect("dir"),
            tempfile::tempdir().expect("dir"),
        ];
        let [first, other] = dirs.each_ref().map(|d| FileIdentity::of_dir(d.path()));
        assert!(token_shown(first, first, other));
        assert!(!token_shown(first, first, first));
        assert!(!token_shown(first, other, first), "the opening's");
        assert!(
            !token_shown(first, other, other),
            "the one it came back with"
        );
        // It could not be read after a good check: that is not "found".
        assert!(!token_shown(first, first, None));
        // Without an identity at the opening there is no token.
        assert!(!token_shown(None, None, other));
    }
}
