//! The vault folder going away and coming back under an open vault (task #399;
//! NFR-REL-01, FR-VLT-04, FR-VLT-01, NFR-USE-02; architecture.md §3.4, *When the vault
//! folder goes away while the vault is open*, rules 2, 3, 4 and 6; ADR-0015).
//!
//! No domain logic: whether the folder is the vault's is serat-vault's answer,
//! [`Vault::check_folder`] while nothing is lost and [`Vault::ask_folder`] while it is. This
//! module asks once a second and carries out what follows.
//!
//! Two threads, because a stat on a dead network share can hang. The **prober** does the
//! asking, one check at a time. The **watch** waits for the answer, says `not_answering`
//! when none has come in time, and acts, without reading the vault itself. Neither is
//! ever joined, so a close does not wait for a check that hangs.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use serat_core::{FolderProblem, VaultError};
use serat_vault::{FileIdentity, TokenLook, Vault};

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

/// What one look found. [`look`] is the one place that decides it.
enum Saw {
    /// The plain check said yes. It ends no loss: only [`Saw::Back`] does.
    Well,
    /// The folder is the vault's again.
    Back {
        token_found: bool,
    },
    No(FolderProblem, Option<FileIdentity>),
    /// The look itself failed, so nothing is concluded from it.
    Nothing,
}

/// While the folder is lost, the question that also says what proves it (rule 4);
/// otherwise the plain check, which costs less.
fn look(vault: &Vault, lost: bool) -> Saw {
    if lost {
        return match vault.ask_folder() {
            Ok(answer) => match answer.problem {
                Some(problem) => Saw::No(problem, answer.identity),
                None => Saw::Back {
                    // *Could not look* counts as not found.
                    token_found: answer.token == TokenLook::Found,
                },
            },
            Err(_) => Saw::Nothing,
        };
    }
    match vault.check_folder("") {
        Ok(()) => Saw::Well,
        Err(VaultError::VaultFolder { problem, .. }) => {
            Saw::No(problem, FileIdentity::of_dir(vault.root()))
        }
        Err(_) => Saw::Nothing,
    }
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
    /// A test's hold on a return, between the state being cleared and the restart.
    pub(crate) before_restart: Option<ProbeHook>,
}

/// The open vault's end of the watch. Dropping it ends both threads.
#[derive(Debug)]
pub(crate) struct FolderWatch {
    /// Dropping it is what ends the watch.
    kick: Sender<()>,
    shown: Arc<Mutex<Option<Shown>>>,
}

/// The folder behind the last `not_recognised`: its number, and the identity it had.
type Shown = (u32, Option<FileIdentity>);

impl FolderWatch {
    /// Start watching the folder of `parts.vault`.
    pub(crate) fn spawn(
        parts: Parts,
        (every, answer_within): (Duration, Duration),
        hook: Option<ProbeHook>,
    ) -> std::io::Result<Self> {
        let (kick, kicked) = channel();
        let (ask, asked) = channel::<bool>();
        let (tell, answers) = channel();
        let vault = Weak::clone(&parts.vault);
        std::thread::Builder::new()
            .name("serat-folder-probe".to_owned())
            .spawn(move || probe(&vault, &asked, &tell, hook.as_ref()))?;
        let shown = Arc::new(Mutex::new(None));
        let watch = Watch {
            parts,
            shown: Arc::clone(&shown),
            lost: None,
            seen: 0,
            seen_identity: None,
        };
        std::thread::Builder::new()
            .name("serat-folder-watch".to_owned())
            .spawn(move || watch.run(&kicked, &ask, &answers, every, answer_within))?;
        Ok(Self { kick, shown })
    }

    /// Check now, not at the next turn: *Try again* was pressed.
    pub(crate) fn check_now(&self) {
        let _ = self.kick.send(());
    }

    /// The identity of the folder that `not_recognised { seen }` was said of, while
    /// that is still the last one said.
    pub(crate) fn shown(&self, seen: u32) -> Option<Option<FileIdentity>> {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .filter(|(number, _)| *number == seen)
            .map(|(_, identity)| identity)
    }
}

fn probe(
    vault: &Weak<Vault>,
    asked: &Receiver<bool>,
    tell: &Sender<Saw>,
    hook: Option<&ProbeHook>,
) {
    while let Ok(lost) = asked.recv() {
        if let Some(hook) = hook {
            hook();
        }
        let Some(vault) = vault.upgrade() else {
            return;
        };
        let saw = look(&vault, lost);
        drop(vault);
        if tell.send(saw).is_err() {
            return;
        }
    }
}

struct Watch {
    parts: Parts,
    shown: Arc<Mutex<Option<Shown>>>,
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
        ask: &Sender<bool>,
        answers: &Receiver<Saw>,
        every: Duration,
        answer_within: Duration,
    ) {
        loop {
            match kicked.recv_timeout(every) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if ask.send(self.lost.is_some()).is_err() {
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
            match answer {
                Saw::No(FolderProblem::Missing, _) => {
                    // Found again after none counts as another.
                    self.seen_identity = None;
                    self.lose(VaultFolderProblem::Missing);
                }
                Saw::No(FolderProblem::NotRecognised, identity) => {
                    if !matches!(self.lost, Some(VaultFolderProblem::NotRecognised { .. }))
                        || self.seen_identity != identity
                    {
                        self.seen += 1;
                        self.seen_identity = identity;
                    }
                    // Before the status says the number.
                    *self.shown.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some((self.seen, identity));
                    self.lose(VaultFolderProblem::NotRecognised { seen: self.seen });
                }
                Saw::Back { token_found } if self.lost.is_some() => self.come_back(token_found),
                // A plain check that was under way when the loss was said ends nothing.
                Saw::Well | Saw::Back { .. } | Saw::Nothing => {}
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
    fn come_back(&mut self, token_found: bool) {
        let (Some(publisher), Some(parts)) =
            (self.parts.publisher.upgrade(), (self.parts.restart)())
        else {
            return;
        };
        if publisher.is_retired() {
            return;
        }
        // Held until `Opening` is said: *Try again* waits, and then has nothing to do.
        let _one = publisher.restarting();
        // The marks of the loss come off only with the token (rules 4 and 5).
        if let Some(editor) = self.parts.editor.upgrade() {
            editor.folder_back(token_found);
        }
        self.lost = None;
        publisher.set_vault_folder(None);
        // Starts the new watch, after which the vault thread compares the tree, the index
        // and the open notes; then the index.
        // A dropped handle that has not finished holds the index: waited for, as at an
        // opening.
        let vault = self.parts.vault.upgrade();
        let earlier = vault.and_then(|v| self.parts.detached.live(v.identity()));
        if let Some(hook) = &self.parts.before_restart {
            hook();
        }
        restart_index(&parts, SeratIndexOpen::default(), earlier);
        if let Some(tree) = self.parts.tree.upgrade() {
            tree.folder_back();
        }
    }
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
