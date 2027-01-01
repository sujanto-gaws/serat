//! Application state, and the four commands' logic.
//!
//! The logic lives here rather than in `commands.rs` so that every rule in
//! `contracts/ipc.rs` can be asserted without a running Tauri application. The
//! `#[tauri::command]` functions next door are three lines each and contain no
//! decisions — which is the shape §2.1 asks for from `serat-app`: wiring, not domain
//! logic. Every capability below comes from `serat-vault` or `serat-index`.
//!
//! The five boundary rules of `contracts/ipc.rs`, and where each is enforced:
//!
//! | Rule | Here |
//! |---|---|
//! | 1 · no command blocks on the index | [`AppState::index_status`] reads a published value; [`AppState::read_file`] and [`AppState::write_file`] never mention the index at all |
//! | 2 · every path is a vault-relative `VaultPath` | [`AppState::resolve`], before any filesystem call |
//! | 3 · only `.md` is writable | [`AppState::write_file`], first |
//! | 4 · a write is optimistically locked on the file hash | [`AppState::write_file`], §6.1 step 2 |
//! | 5 · errors are a closed set | [`crate::error::from_vault_error`], an exhaustive match |

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde::Serialize;

use serat_core::{ContentHash, VaultPath};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

use crate::cli::Boot;
use crate::consumer::{ChangeNotifier, Indexer, LaterTry, OpenCatchUp, SETTLE_BOUND, TREE_GRACE};
use crate::editor::Editor;
use crate::error::from_vault_error;
use crate::extraction::Extraction;
use crate::index::{
    DetachedWriters, IndexActor, IndexHandleSlot, IndexOpen, SeratIndexOpen, StatusPublisher,
    StatusSink, index_dir_for,
};
use crate::ipc::SettingsProblem;
use crate::ipc::{
    AppClosing, AssetArgs, AssetInfo, Backlink, ClosingCancelled, CreateFolderArgs, ExternalChange,
    FileContents, FileWritten, FlushAckArgs, FolderCreated, GitignoreAppended, GitignoreOffer,
    HydrateArgs, Hydrated, HydrationProgress, IndexChanged, IndexRead, IndexState, IndexStatus,
    IpcError, KeybindingChange, KeybindingOverride, LinkResolution, MarkTreeArgs,
    NOT_LOCAL_LIST_MAX, NotLocalList, NotLocalListArgs, NoteAnchors, NoteBufferArgs, NotePathArgs,
    NoteWarnings, OpenVaultArgs, PaintPoints, Patch, REFUSED_NAMES_CAP, ReadAssetRangeArgs,
    ReadFileArgs, RebaseBufferArgs, RefusedName, ResolveLinksArgs, RetryIndexArgs, SavePatchArgs,
    SearchArgs, SearchOutcome, SetKeybindingArgs, SetLivePreviewArgs, SetUiThemeArgs,
    SwitcherQueryArgs, SwitcherResults, ThemeSetting, TreeStatus, TypeRegistry,
    UNREAD_NOTES_LIST_MAX, UiSettings, UnreadNotesList, UnreadNotesListArgs, VaultOpened,
    WriteFileArgs,
};
use crate::settings::{MAX_BINDING_TEXT, Settings};
use crate::startup::{self, PaintEvidenceRejected, Startup, WatcherOutcome};
use crate::switcher::{Switcher, TreePaths};
use crate::tree_stream::{
    FeedConfig, TreeFeed, TreeMarks, TreeSender, standalone_name_walk, standalone_walk,
};
use crate::vault::{Latch, Live, Stage, VaultThread};

/// Where `index://status` goes.
///
/// Installed once, after the Tauri application exists. Before that — and in every test —
/// emitting is a no-op, which is deliberate: the index actor starts publishing before
/// anything has subscribed, and a status nobody heard is not an error. The poll
/// (`index_status`) is what a front end that subscribed late uses to catch up, which is
/// exactly why the contract has both.
#[derive(Default)]
pub struct Events {
    sink: RwLock<Option<StatusFn>>,
    external: RwLock<Option<ExternalFn>>,
    tree_status: RwLock<Option<TreeStatusFn>>,
    changed: RwLock<Option<ChangedFn>>,
    hydrating: std::sync::RwLock<Option<HydratingFn>>,
    closing: RwLock<Option<ClosingFn>>,
    closing_cancelled: RwLock<Option<ClosingCancelledFn>>,
    opened: RwLock<Option<OpenedFn>>,
}

/// The installed `vault://opened` sink.
type OpenedFn = Box<dyn Fn(&VaultOpened) + Send + Sync>;

/// The installed `app://closing` sink. It answers whether the event was emitted.
type ClosingFn = Box<dyn Fn(&AppClosing) -> bool + Send + Sync>;

/// The installed `app://closing-cancelled` sink.
type ClosingCancelledFn = Box<dyn Fn(&ClosingCancelled) + Send + Sync>;

/// The installed `vault://hydrating` sink.
type HydratingFn = Box<dyn Fn(&HydrationProgress) + Send + Sync>;

/// The installed `index://changed` sink.
type ChangedFn = Box<dyn Fn(&IndexChanged) + Send + Sync>;

/// The installed `tree://status` sink.
type TreeStatusFn = Box<dyn Fn(&TreeStatus) + Send + Sync>;

/// The installed sink. Named because the type is long enough that clippy is right to
/// ask, and because `install` and the field should be describing the same thing.
type StatusFn = Box<dyn Fn(&IndexStatus) + Send + Sync>;

/// The installed `note://external-change` sink.
type ExternalFn = Box<dyn Fn(&ExternalChange) + Send + Sync>;

impl std::fmt::Debug for Events {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

impl Events {
    /// Direct every future `vault://opened` at `sink`.
    pub fn install_opened(&self, sink: impl Fn(&VaultOpened) + Send + Sync + 'static) {
        *self
            .opened
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Emit `vault://opened` (task #90, architecture §3.4 "Which vault an event belongs
    /// to"). A no-op with no sink installed, which is the launch vault's case.
    pub fn emit_opened(&self, opened: &VaultOpened) {
        if let Some(sink) = self
            .opened
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(opened);
        }
    }
}

impl Events {
    /// Direct every future status at `sink`.
    pub fn install(&self, sink: impl Fn(&IndexStatus) + Send + Sync + 'static) {
        *self
            .sink
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }
}

impl Events {
    /// Direct every future `note://external-change` at `sink`.
    pub fn install_external(&self, sink: impl Fn(&ExternalChange) + Send + Sync + 'static) {
        *self
            .external
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Announce an external change. Unthrottled; a no-op until a sink is installed.
    pub fn emit_external(&self, change: &ExternalChange) {
        if let Some(sink) = self
            .external
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(change);
        }
    }

    /// Direct every future `vault://hydrating` at `sink`.
    pub fn install_hydrating(&self, sink: impl Fn(&HydrationProgress) + Send + Sync + 'static) {
        *self
            .hydrating
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Report a download. Paced by [`crate::hydrate`]; a no-op until a sink is installed.
    pub fn emit_hydrating(&self, progress: &HydrationProgress) {
        if let Some(sink) = self
            .hydrating
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(progress);
        }
    }

    /// Direct every future `index://changed` at `sink`.
    pub fn install_changed(&self, sink: impl Fn(&IndexChanged) + Send + Sync + 'static) {
        *self
            .changed
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Announce that the index changed. Already throttled by [`ChangeNotifier`]; a
    /// no-op until a sink is installed.
    pub fn emit_changed(&self, changed: &IndexChanged) {
        if let Some(sink) = self
            .changed
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(changed);
        }
    }

    /// Direct every future `app://closing` at `sink`, which returns whether the event
    /// was emitted.
    pub fn install_closing(&self, sink: impl Fn(&AppClosing) -> bool + Send + Sync + 'static) {
        *self
            .closing
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Announce that the vault is about to close. Returns whether it was emitted: if it
    /// was not (or no sink is installed) nobody can ack, so the caller must not wait.
    pub fn emit_closing(&self, closing: &AppClosing) -> bool {
        if let Some(sink) = self
            .closing
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(closing)
        } else {
            false
        }
    }

    /// Direct every future `app://closing-cancelled` at `sink`.
    pub fn install_closing_cancelled(
        &self,
        sink: impl Fn(&ClosingCancelled) + Send + Sync + 'static,
    ) {
        *self
            .closing_cancelled
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Announce that a switch was refused and the vault stays open.
    pub fn emit_closing_cancelled(&self, cancelled: &ClosingCancelled) {
        if let Some(sink) = self
            .closing_cancelled
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(cancelled);
        }
    }

    /// Direct every future `tree://status` at `sink`.
    pub fn install_tree_status(&self, sink: impl Fn(&TreeStatus) + Send + Sync + 'static) {
        *self
            .tree_status
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(sink));
    }

    /// Announce that the tree stream stopped. A no-op until a sink is installed.
    pub fn emit_tree_status(&self, status: &TreeStatus) {
        if let Some(sink) = self
            .tree_status
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(status);
        }
    }
}

impl StatusSink for Arc<Events> {
    fn emit(&self, status: &IndexStatus) {
        if let Some(sink) = self
            .sink
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            sink(status);
        }
    }
}

/// The status publisher as this crate instantiates it.
pub type Publisher = StatusPublisher<Arc<Events>>;

/// How long the vault thread waits for the first painted frame before walking anyway.
///
/// A window that never painted is already a failed start; refusing to walk the vault as
/// well would turn one problem into two, and a user staring at a broken shell is better
/// served by an index that is at least being built.
const WALK_GATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// One open vault and the two threads that serve it.
struct OpenVault {
    vault: Arc<Vault>,
    publisher: Arc<Publisher>,
    /// Kept so the actor outlives the vault it belongs to, and no longer.
    index: Arc<ActorCell>,
    /// The consumer of external changes, and the owner of `index://changed`'s throttle
    /// (the save path calls into it after a submit).
    indexer: Arc<Indexer>,
    /// The quick switcher's corpus, frecency and refresh worker.
    switcher: Arc<Switcher>,
    /// Where `write_file` finds the writer to submit a save through, once the actor
    /// thread has produced one (task #90; see `index::IndexHandleSlot`'s doc comment
    /// for the window in which this is still empty).
    index_handle: IndexHandleSlot,
    /// The vault's one full-text search connection (§4.5 obligation 2).
    search: Arc<crate::reads::SearchSlot>,
    /// Runs SQ and keeps the table sizes its estimates are made from (task #285).
    queries: Arc<crate::query::QueryService>,
    /// Serialises the background index check against rebuilds (task #69).
    checks: Arc<crate::quick_check::QuickCheckRunner>,
    /// The extraction queue over this vault's index (task #294).
    extraction: Arc<Extraction>,
    /// The file tree's stream and the threads that feed it (ADR-0015).
    tree: Arc<TreeFeed>,
    /// The base registry and the buffer commands (ADR-0016).
    editor: Arc<Editor>,
    /// Decides once whether the open's catch-up runs and which walk feeds it.
    catch_up: Arc<OpenCatchUp>,
    /// The downloads in flight, cancelled when the vault closes.
    hydrations: Arc<crate::hydrate::Hydrations>,
    /// Dropping this stops the watcher and the consumer.
    walk: VaultThread,
}

/// How long closing a vault waits for the vault thread (it may be inside a
/// reconciliation, which refuses further reads once the close has begun).
pub(crate) const CLOSE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// A test hook called with the new vault id.
#[cfg(test)]
pub(crate) type SpawnHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Where a test finds the open's publisher after a failed open.
#[cfg(test)]
pub(crate) type PublisherProbe = Arc<Mutex<Option<Arc<Publisher>>>>;

/// The fallible steps of `open_vault_with` after `vault://opened`, one per `?`.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailAt {
    Switcher,
    IndexActor,
    VaultThread,
}

/// Where the open vault's index actor lives. Usually filled by `open_vault_with` itself;
/// when a detached actor still holds the same `index.db` (task #96) it is filled later,
/// by the thread that waited for that one to exit. Cancelling and filling serialise on
/// the one mutex, so an actor is never spawned for a vault that has already closed.
#[derive(Default)]
struct ActorCell {
    state: Mutex<CellState>,
}

#[derive(Default)]
struct CellState {
    actor: Option<IndexActor>,
    cancelled: bool,
}

impl ActorCell {
    fn lock(&self) -> std::sync::MutexGuard<'_, CellState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Run `spawn` and keep its actor, unless the cell was cancelled first. Returns the
    /// spawn's error so the caller can say so.
    fn install(
        &self,
        spawn: impl FnOnce() -> std::io::Result<IndexActor>,
    ) -> Result<(), std::io::Error> {
        let mut state = self.lock();
        if state.cancelled {
            return Ok(());
        }
        state.actor = Some(spawn()?);
        Ok(())
    }

    /// No actor will be installed from now on; hands back the one that is.
    fn cancel(&self) -> Option<IndexActor> {
        let mut state = self.lock();
        state.cancelled = true;
        state.actor.take()
    }
}

/// What a failed open owes (task #90): once `vault://opened` has announced the id, an
/// open that returns `Err` must leave nothing that can carry it. Armed from the
/// publisher's creation, disarmed only by [`OpenAttempt::commit`] at the `replace`.
/// Retire first, then cancel any deferred spawn and join the actor for at most
/// `deadline`: a join that finishes means no status can be mid-emit and the actor has
/// closed its handle. Past the deadline the actor is detached into `registry` (task
/// #96): retire still stops every further emit, and the registry keeps a re-open of the
/// same root from starting a second writer until the detached one has exited.
struct OpenAttempt {
    publisher: Arc<Publisher>,
    index: Arc<ActorCell>,
    registry: Arc<DetachedWriters>,
    root: Option<serat_vault::FileIdentity>,
    deadline: std::time::Duration,
    armed: bool,
}

impl OpenAttempt {
    fn commit(mut self) {
        self.armed = false;
    }
}

impl Drop for OpenAttempt {
    fn drop(&mut self) {
        if self.armed {
            self.publisher.retire();
            if let Some(mut actor) = self.index.cancel() {
                actor.join_or_register(self.deadline, self.root, &self.registry);
            }
        }
    }
}

/// A hook run inside the save path's load.
#[cfg(test)]
pub(crate) type SaveLoadHook = Arc<dyn Fn(&str) + Send + Sync>;

/// The parser, marking the save-phase clock around the parse (task #207). The time since the
/// previous mark is the index side's load; the parse itself ends at the second mark. Used
/// only when `--bench-save-list` armed the timing, and delegates unchanged.
struct TimedParser<'a>(&'a CommonMarkParser);

impl serat_core::NoteParser for TimedParser<'_> {
    fn parse(
        &self,
        path: &VaultPath,
        bytes: &[u8],
    ) -> Result<serat_core::ParsedNote, serat_core::ParseError> {
        use serat_vault::save_phases::{SavePhase, mark};
        mark(SavePhase::Load);
        let parsed = serat_core::NoteParser::parse(self.0, path, bytes);
        mark(SavePhase::Parse);
        parsed
    }
}

/// The index writer, marking the save-phase clock once the submit returns: the time since
/// the parse ended is building the op and queueing it (task #207).
struct TimedWriter<'a>(&'a dyn serat_core::IndexWriter);

impl serat_core::IndexWriter for TimedWriter<'_> {
    fn submit(&self, op: serat_core::IndexOp) -> Result<(), serat_core::IndexError> {
        let sent = self.0.submit(op);
        serat_vault::save_phases::mark(serat_vault::save_phases::SavePhase::Submit);
        sent
    }

    fn flush(&self) -> Result<(), serat_core::IndexError> {
        self.0.flush()
    }
}

/// The vault as the save path's `NoteSource`, calling the hook before each load.
#[cfg(test)]
struct LoadHook<'a> {
    vault: &'a Vault,
    hook: SaveLoadHook,
}

#[cfg(test)]
impl serat_core::NoteSource for LoadHook<'_> {
    fn entries(&self) -> Result<Vec<serat_core::SourceEntry>, serat_core::VaultError> {
        self.vault.entries()
    }

    fn load(&self, path: &VaultPath) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
        (self.hook)(path.as_str());
        self.vault.load(path)
    }
}

/// Which paths a test treats as online-only.
#[cfg(test)]
pub(crate) type Marked = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What a look into a folder found: the failure to open it, or its first entry if it has one.
type FirstEntry = std::io::Result<Option<std::io::Result<()>>>;

fn first_entry(folder: &std::path::Path) -> FirstEntry {
    std::fs::read_dir(folder).map(|mut dir| dir.next().map(|entry| entry.map(drop)))
}

/// Stands in for [`first_entry`] in a test.
#[cfg(test)]
type LookHook = Arc<dyn Fn(&std::path::Path) -> FirstEntry + Send + Sync>;

/// A step about to ask the folder, with the path it asks about.
#[cfg(test)]
type AskHook = Arc<dyn Fn(&std::path::Path) + Send + Sync>;

/// What is to become of the remembered vault (task #464).
enum Remembered {
    /// Nothing is remembered, or it is not to be opened by itself for another reason.
    Nothing,
    /// Its folder, as the settings have it, is left alone: empty, or not there.
    Left(String),
    Opens(PathBuf),
}
/// Test seams on the open path, so the orderings §3.4 states can be forced.
#[derive(Default, Clone)]
pub(crate) struct OpenHooks {
    /// Runs before the folder is asked for its path, identity and ignore file, with no
    /// lock held (task #468).
    #[cfg(test)]
    pub(crate) ask: Option<AskHook>,
    /// Runs on the switcher's thread before it loads the record, and the longest a close
    /// waits for that thread (task #468).
    #[cfg(test)]
    pub(crate) record_load: Option<(AskHook, std::time::Duration)>,
    /// In place of [`CLOSE_LIMIT`].
    #[cfg(test)]
    pub(crate) close_limit: Option<std::time::Duration>,
    /// In place of [`LAUNCH_WAIT`].
    #[cfg(test)]
    pub(crate) launch_wait: Option<std::time::Duration>,
    /// Refuse the launch open its thread.
    #[cfg(test)]
    pub(crate) no_launch_thread: bool,
    /// Answers the look into the remembered folder (task #464).
    #[cfg(test)]
    pub(crate) look: Option<LookHook>,
    /// Called on the vault thread first on every stage, before it is acted on.
    pub(crate) on_stage: Option<Arc<dyn Fn(Stage) + Send + Sync>>,
    /// Called when the open's authoritative walk is about to start, with who runs it:
    /// `"tree"` (the stream's walk) or `"standalone"` (the application's trigger).
    pub(crate) on_walk_start: Option<Arc<dyn Fn(&'static str) + Send + Sync>>,
    /// Fail the open at one of the three fallible steps after `vault://opened`
    /// (task #90's "emit, then a spawn fails"): the seam sits at that step's own `?`.
    #[cfg(test)]
    pub(crate) fail_at: Option<FailAt>,
    /// Called with the new vault id right after `IndexActor::spawn` returned.
    #[cfg(test)]
    pub(crate) after_index_spawn: Option<SpawnHook>,
    /// Make the deferred index-actor spawn fail (task #96 review SF-1).
    #[cfg(test)]
    pub(crate) fail_deferred_spawn: bool,
    /// Judge names by another platform's rules (task #35), so Windows-only refusals are
    /// testable end to end on any runner.
    #[cfg(test)]
    pub(crate) platform: Option<serat_core::Platform>,
    /// Runs right before the opened vault is installed, on the opening thread.
    #[cfg(test)]
    pub(crate) before_install: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Open the vault as one whose root has no identity (task #394).
    #[cfg(test)]
    pub(crate) no_identity: bool,
    /// Paths the opened vault treats as online-only (ADR-0018 C9).
    #[cfg(test)]
    pub(crate) not_local: Option<Marked>,
    /// Called on the thread that rebuilds a damaged index, before it looks at the vault.
    #[cfg(test)]
    pub(crate) before_damage_rebuild: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Called on that thread when it has done what it does.
    #[cfg(test)]
    pub(crate) after_damage_rebuild: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Called by the background index check once it has looked, before it acts on that.
    #[cfg(test)]
    pub(crate) after_check: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs on a download's thread before each chunk, with the bytes read so far.
    #[cfg(test)]
    pub(crate) hydrate_chunk: Option<crate::hydrate::ChunkHook>,
    /// Runs between a download and the re-queue.
    #[cfg(test)]
    pub(crate) after_download: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Mutant switch for task #96's test: ignore the detached-writer registry.
    #[cfg(test)]
    pub(crate) skip_registry_check: bool,
    /// Called with the new vault id right after `VaultThread::spawn_with` returned.
    #[cfg(test)]
    pub(crate) after_vault_spawn: Option<SpawnHook>,
    /// Called with the path at the start of the save path's `NoteSource::load`, after the
    /// slot lock is released (ADR-0020 decision 2's test).
    #[cfg(test)]
    pub(crate) in_save_load: Option<SaveLoadHook>,
    /// Receives the open's publisher as soon as it exists, so a test can inspect it
    /// after the open has failed and dropped everything else.
    #[cfg(test)]
    pub(crate) publisher_probe: Option<PublisherProbe>,
}

impl OpenVault {
    /// Close the vault's index the way the architecture requires (section 3.1.1 item 6):
    /// the consumer stops first, so nothing submits behind the close, then the handle is
    /// taken from the slot and closed cleanly. Without this every session reads as
    /// unclean at the next open.
    ///
    /// Bounded: the stop flag makes every reconciliation (the vault thread's, and the
    /// detached catch-up's) refuse further reads, and the vault thread is joined with a
    /// deadline. The detached open-time walk, which cannot be interrupted, ends on its
    /// own and finds the indexer stopped. A second close request while this runs
    /// waits for it (`AppState::close_after_flush`, under `opening`); if the process is killed mid-close
    /// the marker is unset and the next open reads it as unclean.
    fn shut_down(mut self, detached: &DetachedWriters) {
        // Before the slot is looked in: an actor that fills it afterwards sees the
        // retirement and closes the handle itself (task #96).
        self.publisher.retire();
        self.hydrations.cancel_all();
        self.indexer.notifier().close();
        self.indexer.stop();
        self.catch_up.cancel();
        // Before the writer stops: kills the workers (task #294).
        let clean_up = self.extraction.close(CLOSE_DEADLINE);
        self.walk.stop_within(CLOSE_DEADLINE);
        // The tree stream is over: its session releases its sink now (task #68).
        self.tree.close();
        // The actor was never joined here, so one still inside an open or a rebuild
        // outlived its vault with nothing recording it (task #96). It is registered so
        // a re-open of this root waits for it; nothing here waits for it.
        if let Some(mut actor) = self.index.cancel() {
            actor.detach_into(self.vault.identity(), detached);
        }
        self.switcher.shut_down();
        let handle = self
            .index_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(mut handle) = handle
            && let Err(err) = {
                // Damage the writer met since the last tick is remembered too.
                if handle.writer_status().damaged() {
                    handle.distrust();
                }
                handle.close()
            }
        {
            eprintln!("serat: the index did not close cleanly: {err}");
        }
        // Last: an exit cut short here has lost nothing but some cache garbage.
        if let Some(clean_up) = clean_up {
            clean_up.run();
        }
    }
}

/// What the vault thread's watcher output is handed to: the tree, then the buffers.
/// Each is shielded, so a panic in one (a sink that panics) cannot take down the thread
/// that owns the watcher.
struct LiveBridge {
    tree: Arc<TreeFeed>,
    editor: Arc<Editor>,
    indexer: Arc<Indexer>,
}

impl Live for LiveBridge {
    fn path_changed(&self, path: &VaultPath) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.tree.path_changed(path);
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.editor.path_changed(path);
        }));
    }

    fn paths_changed(&self, paths: &[VaultPath]) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.indexer.index_paths(paths);
        }));
    }

    fn dir_changed(&self, dir: &VaultPath) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.tree.dir_changed(dir);
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.indexer.dir_changed(dir);
        }));
    }

    fn rescan_required(&self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.tree.rescan_all();
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.indexer.rescan();
        }));
    }

    fn tick(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.indexer.tick(now)))
            .unwrap_or(None)
    }
}

/// Which of §3.1.1's three outcomes a `write_file` call's index submission took.
///
/// F-382: an empty [`IndexHandleSlot`] is indistinguishable, from `write_file`'s own
/// return value, between a legitimate startup race, an opener that never produces a
/// handle, and an open that failed -- all three fall back silently to the watcher path,
/// and a benchmark measuring "the real save path" (task #94) cannot tell that from a
/// genuine submission unless something counts them apart. This is F-19 one level up:
/// a fast p95 over saves that never reached the writer is exactly the flattering
/// number that finding is named for.
///
/// Snapshotted rather than streamed, because the three counters are process-lifetime
/// totals a caller diffs across a run (`before`/`after`), not an event a subscriber
/// needs told about -- there is no product decision that turns on one save's outcome,
/// only a harness's need to audit many of them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SavePathOutcomes {
    /// The slot had no handle yet (or ever) when `write_file` looked. Falls back to
    /// the watcher's own event for this file; nothing was recorded for echo
    /// suppression, so nothing is lost, only slower (design goal 5).
    pub handle_missing: u64,
    /// A handle was found and `IndexHandle::apply`'s submit was refused --
    /// ordinary backpressure (`IndexError::QueueFull`) or a writer already gone
    /// (`WriterStopped`). Also falls back to the watcher.
    pub writer_refused: u64,
    /// A handle was found and the submit was accepted. This is the count NFR-PRF-03
    /// actually governs.
    pub submitted: u64,
}

/// Everything the shell owns.
pub struct AppState {
    /// The cold-start timeline. Public because `main` and the window builder mark it.
    pub startup: Arc<Startup>,
    /// The event channel, installed once the Tauri application exists.
    pub events: Arc<Events>,
    /// What the process was asked to do.
    pub boot: Boot,
    settings: Mutex<Settings>,
    settings_path: Option<PathBuf>,
    /// Held by [`AppState::apply_ui_theme`].
    theme_apply: Mutex<()>,
    /// How long the tree walk and the vault thread wait for the first paint.
    walk_gate: std::time::Duration,
    /// Where the extraction worker binaries are (`crate::extraction`).
    worker_dir: PathBuf,
    hooks: OpenHooks,
    /// Index actors detached past their deadline, by `index.db` (task #96).
    detached: Arc<DetachedWriters>,
    /// How long a failed open waits for its index actor (default `CLOSE_DEADLINE`).
    actor_deadline: std::time::Duration,
    /// How long the open's catch-up waits for the index to settle (default
    /// `SETTLE_BOUND`), counted from when the actor exists.
    settle_bound: std::time::Duration,
    /// Serialises opens: two concurrent `open_vault` calls must not both find nothing
    /// to close.
    opening: Mutex<()>,
    open: RwLock<Option<OpenVault>>,
    vaults_opened: AtomicU64,
    /// The open at launch (task #468).
    launch: launch::Launch,
    /// Backing counters for [`AppState::save_path_outcomes`] (F-382). Process
    /// lifetime, not per-vault: a benchmark diffs two snapshots around its own run
    /// rather than needing them reset on `open_vault`.
    save_handle_missing: AtomicU64,
    save_writer_refused: AtomicU64,
    save_submitted: AtomicU64,
    /// ADR-0017: bytes the `serat-asset` handler and `read_asset_range` may hold in
    /// flight at once, across every concurrent request.
    asset_budget: crate::asset::ByteBudget,
    /// The bounded flush before close (NFR-REL-01): what is being waited on, and the
    /// editor's answer.
    flush: Mutex<FlushState>,
    flush_cv: std::sync::Condvar,
    /// How many `app://closing` this process has asked with; the last one's number.
    closing_attempts: std::sync::atomic::AtomicU32,
    /// The wait for `flush_ack`, [`CLOSING_FLUSH_DEADLINE`] in the application.
    flush_deadline: std::time::Duration,
    window_destroyed: std::sync::atomic::AtomicBool,
    /// How long the writer must be idle before the background index check, and the least
    /// spacing between two (task #69). Tests shorten both.
    check_timing: (std::time::Duration, std::time::Duration),
    /// The exit's close has run (task #151 review): a folder picked after it must not open
    /// a vault nothing will close. Set under `opening`, so a pick either opens first (and
    /// the close that follows takes it down) or finds this set.
    closed_for_exit: std::sync::atomic::AtomicBool,
    /// When [`CLOSE_LIMIT`] runs out: set by the first that closes.
    close_by: Mutex<Option<std::time::Instant>>,
    /// Test seam (task #49): a note whose `read_file` sleeps, standing for a slow disk.
    #[cfg(test)]
    pub(crate) slow_read: Mutex<Option<(String, std::time::Duration)>>,
    /// Test seam (task #133): how long `update_settings` holds the settings lock, standing
    /// for a slow settings-file write, and a channel it signals once the lock is taken so a
    /// test waits on the fact rather than on a sleep.
    #[cfg(test)]
    pub(crate) slow_settings_write:
        Mutex<Option<(std::time::Duration, std::sync::mpsc::Sender<()>)>>,
}

/// The bound on the wait for `flush_ack` (`contracts/ipc.rs::CLOSING_FLUSH_DEADLINE_MS`).
pub const CLOSING_FLUSH_DEADLINE: std::time::Duration =
    std::time::Duration::from_millis(crate::ipc::CLOSING_FLUSH_DEADLINE_MS);

/// Closing has this long in all, from the close request (NFR-REL-01, US-06; task #472;
/// architecture §3.4): the editor's flush ([`CLOSING_FLUSH_DEADLINE`]), the wait for
/// `opening`, the vault's close and what `RunEvent::Exit` still does. Past it the window is
/// destroyed and the process exits with the vault unclosed: the clean-close marker is then
/// unset and the next open compares mtimes.
pub const CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);

/// The wait in progress, if any: set only while `flush_ack` can end it. A close and a
/// vault switch are serialised by `opening`, not by this.
#[derive(Default)]
struct FlushState {
    wait: Option<FlushWait>,
}

/// Clears [`FlushState`] on drop, panic included.
struct CloseGuard<'a>(&'a AppState);

impl Drop for CloseGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .0
            .flush
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state = FlushState::default();
        self.0.flush_cv.notify_all();
    }
}

/// One bounded wait for `flush_ack`.
struct FlushWait {
    vault_id: String,
    attempt: u32,
    /// The ack's `saved`, once one has arrived.
    ack: Option<bool>,
}

/// What [`AppState::flush_editor`] found. The vault is still open.
struct Flush {
    outcome: FlushOutcome,
    /// The `app://closing` that was emitted, if one was.
    asked: Option<AppClosing>,
    /// Closing loses no text: there was nothing to ask about, or the editor said so.
    saved: bool,
}

/// How the wait of a [`AppState::close_after_flush`] call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushOutcome {
    /// No wait: no vault was open, or the editor could not be told.
    Immediate,
    /// The editor acked.
    Acked,
    /// No ack inside the deadline.
    TimedOut,
}

/// Dropping the state without `close_vault` (a start that failed, a test) still joins the
/// vault's threads, so it is waited for only as long as a close is (task #472).
impl Drop for AppState {
    fn drop(&mut self) {
        let open = self
            .open
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(open) = open else {
            return;
        };
        let time_left = self.close_time_left();
        let (done, dropped) = std::sync::mpsc::channel();
        // A thread that cannot be had drops the closure, and the vault with it, here.
        let spawned = std::thread::Builder::new()
            .name("serat-drop-vault".to_owned())
            .spawn(move || {
                drop(open);
                let _ = done.send(());
            });
        if spawned.is_ok() && dropped.recv_timeout(time_left).is_err() {
            eprintln!("serat: the vault's threads did not stop in time; left behind");
        }
    }
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("boot", &self.boot)
            .finish_non_exhaustive()
    }
}

impl AppState {
    /// Load settings and build the state. Runs on the main thread, first row of §3.4.
    ///
    /// Returns the state and anything that went wrong reading settings: a message
    /// to log and the replaced values to show (task #263), never an error to handle,
    /// because a broken settings file must not stop the window opening.
    #[must_use]
    pub fn new(startup: Arc<Startup>, boot: Boot) -> (Self, Option<String>, Vec<SettingsProblem>) {
        let loaded = Settings::load();
        let state = Self {
            startup,
            events: Arc::new(Events::default()),
            flush: Mutex::new(FlushState::default()),
            flush_cv: std::sync::Condvar::new(),
            closing_attempts: std::sync::atomic::AtomicU32::new(0),
            flush_deadline: CLOSING_FLUSH_DEADLINE,
            window_destroyed: std::sync::atomic::AtomicBool::new(false),
            check_timing: (
                crate::quick_check::IDLE_BEFORE_CHECK,
                crate::quick_check::MIN_SPACING,
            ),
            closed_for_exit: std::sync::atomic::AtomicBool::new(false),
            close_by: Mutex::new(None),
            #[cfg(test)]
            slow_read: Mutex::new(None),
            #[cfg(test)]
            slow_settings_write: Mutex::new(None),
            boot,
            settings: Mutex::new(loaded.settings),
            settings_path: loaded.path,
            theme_apply: Mutex::new(()),
            walk_gate: WALK_GATE_TIMEOUT,
            worker_dir: crate::extraction::installed_worker_dir(),
            hooks: OpenHooks::default(),
            detached: Arc::default(),
            actor_deadline: CLOSE_DEADLINE,
            settle_bound: SETTLE_BOUND,
            opening: Mutex::new(()),
            open: RwLock::new(None),
            vaults_opened: AtomicU64::new(0),
            launch: launch::Launch::default(),
            save_handle_missing: AtomicU64::new(0),
            save_writer_refused: AtomicU64::new(0),
            save_submitted: AtomicU64::new(0),
            asset_budget: crate::asset::ByteBudget::new(crate::asset::IN_FLIGHT_BYTES),
        };
        (state, loaded.problem, loaded.problems)
    }

    /// As [`AppState::new`], with settings supplied rather than loaded. For tests.
    #[must_use]
    pub fn with_settings(startup: Arc<Startup>, boot: Boot, settings: Settings) -> Self {
        Self {
            startup,
            events: Arc::new(Events::default()),
            flush: Mutex::new(FlushState::default()),
            flush_cv: std::sync::Condvar::new(),
            closing_attempts: std::sync::atomic::AtomicU32::new(0),
            flush_deadline: CLOSING_FLUSH_DEADLINE,
            window_destroyed: std::sync::atomic::AtomicBool::new(false),
            check_timing: (
                crate::quick_check::IDLE_BEFORE_CHECK,
                crate::quick_check::MIN_SPACING,
            ),
            closed_for_exit: std::sync::atomic::AtomicBool::new(false),
            close_by: Mutex::new(None),
            #[cfg(test)]
            slow_read: Mutex::new(None),
            #[cfg(test)]
            slow_settings_write: Mutex::new(None),
            boot,
            settings: Mutex::new(settings),
            settings_path: None,
            theme_apply: Mutex::new(()),
            walk_gate: WALK_GATE_TIMEOUT,
            worker_dir: crate::extraction::installed_worker_dir(),
            hooks: OpenHooks::default(),
            detached: Arc::default(),
            actor_deadline: CLOSE_DEADLINE,
            settle_bound: SETTLE_BOUND,
            opening: Mutex::new(()),
            open: RwLock::new(None),
            vaults_opened: AtomicU64::new(0),
            launch: launch::Launch::default(),
            save_handle_missing: AtomicU64::new(0),
            save_writer_refused: AtomicU64::new(0),
            save_submitted: AtomicU64::new(0),
            asset_budget: crate::asset::ByteBudget::new(crate::asset::IN_FLIGHT_BYTES),
        }
    }

    /// How long the tree walk and the vault thread wait for the first paint before
    /// walking anyway (default five seconds). For tests and harnesses that never paint.
    #[must_use]
    pub fn with_walk_gate(mut self, gate: std::time::Duration) -> Self {
        self.walk_gate = gate;
        self
    }

    /// How long a window close and a vault switch wait for `flush_ack` (default
    /// [`CLOSING_FLUSH_DEADLINE`]). For tests.
    #[must_use]
    pub fn with_flush_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.flush_deadline = deadline;
        self
    }

    pub(crate) fn flush_deadline(&self) -> std::time::Duration {
        self.flush_deadline
    }

    /// Look for the extraction workers in `dir`, an absolute path, instead of beside
    /// the executable. For tests and harnesses. No command or setting reaches it: what
    /// it names is run.
    #[must_use]
    pub fn with_worker_dir(mut self, dir: PathBuf) -> Self {
        self.worker_dir = dir;
        self
    }

    /// Shorter idle and spacing for the background index check, for tests (task #69).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_check_timing(
        mut self,
        idle: std::time::Duration,
        spacing: std::time::Duration,
    ) -> Self {
        self.check_timing = (idle, spacing);
        self
    }

    /// A shorter wait for a failed open's index actor, so a test can detach one.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_actor_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.actor_deadline = deadline;
        self
    }

    /// A shorter settle bound, so a test can outlast it.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_settle_bound(mut self, bound: std::time::Duration) -> Self {
        self.settle_bound = bound;
        self
    }

    /// Share another state's detached-writer registry: the registry is process-wide in
    /// effect (one `index.db`, one writer), and a test needs a second state to re-open
    /// without the first one's failure seam.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_detached(mut self, detached: Arc<DetachedWriters>) -> Self {
        self.detached = detached;
        self
    }

    /// Whether the open vault's indexer owes a whole-vault rescan, for tests.
    #[cfg(test)]
    pub(crate) fn rescan_owed(&self) -> bool {
        self.open_lock()
            .as_ref()
            .is_some_and(|open| open.indexer.rescan_owed())
    }

    /// Detached index actors still live, for tests.
    #[cfg(test)]
    pub(crate) fn detached_writers(&self) -> Arc<DetachedWriters> {
        Arc::clone(&self.detached)
    }

    /// Install test seams on the open path.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_open_hooks(mut self, hooks: OpenHooks) -> Self {
        self.hooks = hooks;
        self
    }

    // -- commands -----------------------------------------------------------

    /// The test seam for one fallible step of the open.
    #[cfg(test)]
    fn inject(&self, at: FailAt, root: &std::path::Path) -> Result<(), IpcError> {
        if self.hooks.fail_at == Some(at) {
            return Err(IpcError::Io {
                path: root.display().to_string(),
                message: format!("injected failure at {at:?} after vault://opened"),
            });
        }
        Ok(())
    }

    /// `open_vault`. FR-VLT-01, FR-VLT-02, NFR-PRF-01.
    ///
    /// Returns as soon as the root is canonicalised and readable. It does not wait for
    /// the walk, the index open, or a rebuild — all three report over
    /// `index://status`. That is the contract that keeps the window inside 400 ms
    /// (§3.4), and it is what `the_command_returns_without_waiting_for_the_index`
    /// asserts.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] if the root does not exist, is not a directory, or
    /// cannot be read; [`IpcError::Io`] if a thread cannot be created.
    pub fn open_vault(&self, args: OpenVaultArgs) -> Result<VaultOpened, IpcError> {
        self.open_vault_with(args, SeratIndexOpen::default())
    }

    /// [`AppState::open_vault`] with the open check injected, so the actor's
    /// asynchrony can be tested against something slow enough to catch a caller that
    /// waits.
    ///
    /// # Errors
    ///
    /// As [`AppState::open_vault`].
    pub fn open_vault_with<O: IndexOpen>(
        &self,
        args: OpenVaultArgs,
        opener: O,
    ) -> Result<VaultOpened, IpcError> {
        // Before `opening`: a folder that does not answer holds up no other open, and not
        // the window's close (task #468).
        let path = args.root.clone();
        let asked = self.ask_folder(args)?;
        let opening = self.lock_opening();
        if self.window_closing() {
            return Err(IpcError::Io {
                path,
                message: "the window is closing".to_owned(),
            });
        }
        self.open_vault_guarded(&opening, asked, opener, false)
    }

    /// Ask the folder for its path, its identity and its ignore file. Writes nothing, and
    /// no lock is held: on a dead share this waits as long as the system does.
    fn ask_folder(&self, args: OpenVaultArgs) -> Result<Vault, IpcError> {
        let requested = PathBuf::from(&args.root);
        #[cfg(test)]
        if let Some(hook) = &self.hooks.ask {
            hook(&requested);
        }
        let opened =
            Vault::open(&requested).map_err(|_| IpcError::VaultNotFound { path: args.root })?;
        #[cfg(test)]
        let opened = match self.hooks.platform {
            Some(platform) => opened.with_platform(platform),
            None => opened,
        };
        #[cfg(test)]
        let opened = match &self.hooks.not_local {
            Some(marked) => {
                let marked = Arc::clone(marked);
                opened.with_not_local(move |rel| marked(rel))
            }
            None => opened,
        };
        #[cfg(test)]
        let opened = if self.hooks.no_identity {
            opened.without_identity()
        } else {
            opened
        };
        Ok(opened)
    }

    /// The body of [`AppState::open_vault_with`], for a caller that already holds `opening`
    /// and has asked the folder (`choose_vault_with` checks for the window's close under
    /// it, then opens under the same guard). `by_launch`: this is the launch's own open.
    fn open_vault_guarded<O: IndexOpen>(
        &self,
        opening: &std::sync::MutexGuard<'_, ()>,
        opened: Vault,
        mut opener: O,
        by_launch: bool,
    ) -> Result<VaultOpened, IpcError> {
        let vault = Arc::new(opened);
        let root = vault.root().to_path_buf();

        // The new root is valid; only now is the old vault closed, and *before* the new
        // one's actor, watcher and consumer exist. Two writers on one `index.db` (the
        // same root reopened), or the old close setting `clean_close` after the new
        // open cleared it, are the failures this order rules out. The editor gets its
        // bounded flush first (NFR-REL-01): this runs off the webview's thread. Unless it
        // says that nothing is unsaved the old vault stays, and the new one, of which
        // nothing exists yet, is dropped (task #390).
        self.close_for_switch(opening, self.flush_deadline)?;

        let vault_id = self.mint_vault_id(by_launch);
        // The ruled point (architecture §3.4 "Which vault an event belongs to"): after the
        // old vault is closed and the new id is minted, before anything that can carry
        // that id exists. The three steps below can still fail through `?`; the front end
        // then treats the window as having no vault open (see `VAULT_OPENED_EVENT`).
        // ADR-0001 (task #96): if an actor detached by an earlier close still holds this
        // root's index, the open is deferred and says why (task #117), from the first word
        // the front end hears.
        #[cfg(test)]
        let skip_check = self.hooks.skip_registry_check;
        #[cfg(not(test))]
        let skip_check = false;
        let blocker = if skip_check {
            None
        } else {
            self.detached.live(vault.identity())
        };
        let opening_reason = blocker
            .as_ref()
            .map(|_| crate::ipc::OpeningReason::PreviousIndexStillClosing);
        self.events.emit_opened(&VaultOpened {
            root: root.display().to_string(),
            vault_id: vault_id.clone(),
            index: IndexState::Opening {
                reason: opening_reason,
            },
        });
        let publisher = Arc::new(
            Publisher::new(
                vault_id.clone(),
                Arc::clone(&self.startup),
                Arc::clone(&self.events),
            )
            .with_opening_reason(opening_reason)
            // FR-VLT-01: a name the walk or the watcher refused is counted into every
            // status, so "N names not shown" is a fact of the status, not a second poll.
            .with_refusals(vault.refusals().clone()),
        );
        // Task #35: a refusal after the open (the watcher's) reaches the front end now,
        // not with the next state change.
        publisher.watch_refusals();
        #[cfg(test)]
        if let Some(probe) = &self.hooks.publisher_probe {
            *probe.lock().expect("probe") = Some(Arc::clone(&publisher));
        }
        let index_cell = Arc::new(ActorCell::default());
        let attempt = OpenAttempt {
            publisher: Arc::clone(&publisher),
            index: Arc::clone(&index_cell),
            registry: Arc::clone(&self.detached),
            root: vault.identity(),
            deadline: self.actor_deadline,
            armed: true,
        };

        // §3.4's first `t_usable` precondition: the vault is not usable until the open
        // check has finished and the index state is *known*. The actor tells us by
        // publishing anything other than `Opening`; `Rebuilding` and `Unavailable`
        // settle it as much as `Ready` does.
        let settled = Arc::clone(&self.startup);
        // ADR-0001: one writer per `index.db`. If an actor detached by an earlier close
        // or failed open still holds this root's index, the vault opens without one --
        // the publisher stays at `Opening` -- and a thread starts it once that one has
        // exited. Nothing here waits, and `opening` is not held across the wait. The
        // catch-up gate's settle clock does not start until that actor exists.
        let catch_up_gate = Arc::new(if blocker.is_some() {
            OpenCatchUp::awaiting_actor(self.settle_bound, TREE_GRACE)
        } else {
            OpenCatchUp::new(self.settle_bound, TREE_GRACE)
        });
        let publishing = Arc::clone(&catch_up_gate);
        let tree_paths = Arc::new(TreePaths::default());
        #[cfg(test)]
        self.inject(FailAt::Switcher, &root)?;
        let switcher = self
            .switcher(&vault, &root, Arc::clone(&tree_paths))
            .map_err(|err| IpcError::Io {
                path: root.display().to_string(),
                message: format!("could not start the switcher thread: {err}"),
            })?;
        let observing = Arc::clone(&switcher);
        let queries = Arc::new(crate::query::QueryService::default());
        // A rebuild commits in bulk, which the commit observer does not see.
        let recounting = Arc::clone(&queries);
        let index_handle: IndexHandleSlot = Arc::new(Mutex::new(None));
        // Task #294: started once the index is `Ready` and caught up, never during a
        // rebuild's first pass.
        let extraction = Extraction::new(
            Arc::clone(&vault),
            self.worker_dir.clone(),
            &publisher,
            Arc::clone(&index_handle),
        );
        let extracting = Arc::downgrade(&extraction);
        // #404: the one later try at the notes the disk refused; a rebuild sets its time.
        let later = Arc::new(LaterTry::default());
        let rebuilt = Arc::clone(&later);
        publisher.on_publish(move |state| {
            recounting.index_changed();
            rebuilt.index_published(state);
            if let Some(extraction) = extracting.upgrade() {
                extraction.index_published(state);
            }
            publishing.index_published(state);
            if !matches!(state, IndexState::Opening { .. }) {
                settled.mark_index_settled();
            }
            observing.index_state_changed(matches!(state, IndexState::Ready { .. }));
        });

        // ADR-0020 decision 3: `index://changed` is announced by the writer's commit
        // observer, so the notifier exists, and the opener holds the observer, before
        // any actor is started (here, or by the deferred spawn below). The observer is
        // weak: the writer thread must not keep the notifier, and through it the
        // switcher, alive after the vault is gone.
        let notifier = Arc::new(ChangeNotifier::new(
            vault_id.clone(),
            Arc::clone(&self.events),
        ));
        let refreshing = Arc::clone(&switcher);
        // Takes only the query cache's mutex, never held across anything that waits.
        let recounting = Arc::clone(&queries);
        notifier.on_change(move || {
            recounting.index_changed();
            refreshing.index_changed();
        });
        opener.install_commit_observer(notifier.commit_observer());
        opener.expect_folder(vault.identity());

        let epoch = crate::index::HandleEpoch::default();
        #[cfg(test)]
        self.inject(FailAt::IndexActor, &root)?;
        if let Some(blocker) = blocker {
            let (cell, publisher, slot, epoch, gate) = (
                Arc::clone(&index_cell),
                Arc::clone(&publisher),
                Arc::clone(&index_handle),
                Arc::clone(&epoch),
                Arc::clone(&catch_up_gate),
            );
            let (deferred_root, dir) = (root.clone(), index_dir_for(&root));
            #[cfg(test)]
            let fail_spawn = self.hooks.fail_deferred_spawn;
            let unavailable = Arc::clone(&publisher);
            std::thread::Builder::new()
                .name("serat-index-deferred".to_owned())
                .spawn(move || {
                    while !blocker.done() {
                        if cell.lock().cancelled {
                            gate.actor_started();
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let unavailable_path = dir.display().to_string();
                    // The previous actor has exited: the reason no longer holds. Cleared
                    // before the real actor exists, so its first state replaces a plain
                    // `Opening` and the strip never keeps a reason past the wait.
                    unavailable.publish(IndexState::Opening { reason: None });
                    let installed = cell.install(|| {
                        #[cfg(test)]
                        if fail_spawn {
                            return Err(std::io::Error::other("injected spawn failure"));
                        }
                        IndexActor::spawn_into(slot, publisher, opener, deferred_root, dir, epoch)
                    });
                    // The vault is already open here, so a failed spawn must be seen:
                    // left alone the index would read `Opening` for the whole session
                    // (goal 5).
                    if let Err(err) = installed {
                        eprintln!("serat: the deferred index thread could not start: {err}");
                        unavailable.publish(IndexState::Unavailable {
                            message: format!("could not start the index thread: {err}"),
                            path: unavailable_path,
                        });
                    }
                    // Now, not before: the claimants' settle clocks start here, whether
                    // or not the spawn succeeded (a failed one then times out as usual).
                    gate.actor_started();
                })
                .map_err(|err| IpcError::Io {
                    path: root.display().to_string(),
                    message: format!("could not start the index thread: {err}"),
                })?;
        } else {
            let spawned = IndexActor::spawn_into(
                Arc::clone(&index_handle),
                Arc::clone(&publisher),
                opener,
                root.clone(),
                index_dir_for(&root),
                Arc::clone(&epoch),
            );
            // Immediately after the spawn, before its `?`, so no later statement can
            // sit between the thread starting and this point (the ordering test's hold).
            #[cfg(test)]
            if let Some(hook) = &self.hooks.after_index_spawn {
                hook(&vault_id);
            }
            let index = spawned.map_err(|err| IpcError::Io {
                path: root.display().to_string(),
                message: format!("could not start the index thread: {err}"),
            })?;
            let _ = index_cell.install(|| Ok(index));
        }

        // §3.4 puts the walk off the critical path; measured, being on another thread
        // is not enough to achieve that (see `crate::vault`). The tree's gate holds the
        // walk until the shell has painted *and* the watcher has settled -- so nothing
        // changing in the meantime is missed (§3.4's ordering rule).
        let startup = Arc::clone(&self.startup);
        let tree_gate = Arc::clone(&self.startup);
        let gate_timeout = self.walk_gate;
        let watcher_settled = Arc::new(Latch::default());
        let gate_latch = Arc::clone(&watcher_settled);
        let ready = Arc::clone(&publisher);
        let events = Arc::clone(&self.events);
        let stopped_id = vault_id.clone();
        // The gate: the first paint, then the watcher (section 3.4's order). A false
        // wait on the watcher is recorded, not swallowed: the walk then starts without
        // the watcher's guarantee.
        // Returns whether the first paint arrived: the trigger's grace for a tree is
        // pointless when it did not (a headless run, a window that never painted).
        let gate: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            let painted = tree_gate.wait_for_first_paint(gate_timeout);
            if !gate_latch.wait(WALK_GATE_TIMEOUT) {
                eprintln!(
                    "serat: the watcher was not registered after {WALK_GATE_TIMEOUT:?}; \
                     the walk starts without it"
                );
            }
            painted
        });
        let tree_gate_fn = Arc::clone(&gate);

        let indexer = Arc::new(
            Indexer::new(Arc::clone(&vault), Arc::clone(&index_handle), notifier)
                .with_later_try(later),
        );
        let refused = Arc::downgrade(&switcher);
        indexer.refused_notes_from(move || {
            refused
                .upgrade()
                .map(|switcher| switcher.not_readable())
                .unwrap_or_default()
        });
        let search = Arc::new(crate::reads::SearchSlot::new(Arc::clone(&epoch)));
        let checks = Arc::new(crate::quick_check::QuickCheckRunner::new(Arc::clone(
            indexer.activity(),
        )));
        // Task #69: after an unclean shutdown, once the open's catch-up is done, check the
        // index in the background and rebuild it if SQLite finds damage.
        // The hook lives in the indexer, and the check thread waits seconds for the writer to be
        // idle, so neither holds the vault's parts strongly: the publisher's observer reaches the
        // catch-up gate, whose callback holds the indexer, and a strong reference kept for the
        // wait would keep the index handle (and its writer lock) alive after the vault was
        // dropped. Everything is upgraded only while it is being used.
        let weak_parts = WeakParts {
            vault: Arc::downgrade(&vault),
            publisher: Arc::downgrade(&publisher),
            slot: Arc::downgrade(&index_handle),
            search: Arc::downgrade(&search),
            indexer: Arc::downgrade(&indexer),
            extraction: Arc::downgrade(&extraction),
            detached: Arc::clone(&self.detached),
        };
        // #423: what the consumer learns of the index's health.
        let told = Arc::downgrade(&publisher);
        indexer.on_behind(move |cause| {
            if let Some(publisher) = told.upgrade() {
                publisher.set_behind(cause.map(behind_cause));
            }
        });
        let (damaged, damaged_checks) = (weak_parts.clone(), Arc::clone(&checks));
        #[cfg(test)]
        let held = self.hooks.before_damage_rebuild.clone();
        #[cfg(test)]
        let done = self.hooks.after_damage_rebuild.clone();
        indexer.on_damage(move |met| {
            let (weak, checks) = (damaged.clone(), Arc::clone(&damaged_checks));
            #[cfg(test)]
            let held = held.clone();
            #[cfg(test)]
            let done = done.clone();
            let spawned = std::thread::Builder::new()
                .name("serat-damage-rebuild".to_owned())
                .spawn(move || {
                    #[cfg(test)]
                    if let Some(hook) = held {
                        hook();
                    }
                    // Nothing for a vault that has closed: the next open rebuilds.
                    let Some(parts) = weak.live(&checks) else {
                        return;
                    };
                    let reason = crate::ipc::RebuildReason::Corrupt;
                    if let Err(err) = rebuild_open_index(&parts, reason, Some(&met)) {
                        eprintln!("serat: the damaged index was not rebuilt: {err:?}");
                    }
                    #[cfg(test)]
                    if let Some(hook) = done {
                        hook();
                    }
                });
            if let Err(err) = &spawned {
                eprintln!("serat: the rebuild of the damaged index could not start: {err}");
            }
            spawned.is_ok()
        });
        let hook_checks = Arc::clone(&checks);
        let timing = self.check_timing;
        #[cfg(test)]
        let checked = self.hooks.after_check.clone();
        #[cfg(not(test))]
        let checked: Option<Arc<dyn Fn() + Send + Sync>> = None;
        let extracting = Arc::downgrade(&extraction);
        indexer.on_caught_up(move |unclean| {
            if let Some(extraction) = extracting.upgrade() {
                extraction.start();
            }
            if !unclean {
                return;
            }
            let (weak, checks) = (weak_parts.clone(), Arc::clone(&hook_checks));
            let checked = checked.clone();
            let spawned = std::thread::Builder::new()
                .name("serat-quick-check".to_owned())
                .spawn(move || {
                    background_index_check(&weak, &checks, timing, checked.as_deref());
                });
            if let Err(err) = spawned {
                eprintln!("serat: the background index check could not start: {err}");
            }
        });
        // A claim that gives up because the index never settled owes a rescan rather than
        // dropping the open's catch-up (task #96 review B1).
        let owing = Arc::clone(&indexer);
        catch_up_gate.on_unsettled(move || owing.owe_rescan());
        let walk_start = Arc::clone(&indexer);
        let walk_failed = Arc::clone(&indexer);
        let catch_up = Arc::clone(&indexer);
        let walk_failed_on_spawn = Arc::clone(&indexer);
        let walk_startup = Arc::clone(&self.startup);
        let walk_done = Arc::clone(&publisher);
        let walk_refusals = vault.refusals().clone();
        let start_hook = self.hooks.on_walk_start.clone();
        let stage_hook = self.hooks.on_stage.clone();
        let on_start: Arc<dyn Fn(&'static str) + Send + Sync> = Arc::new(move |who| {
            if let Some(hook) = &start_hook {
                hook(who);
            }
            walk_start.walk_started();
        });
        let on_failed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || walk_failed.walk_failed());
        let stamp_guard = Arc::clone(&indexer);
        let on_complete: Arc<dyn Fn(u32) + Send + Sync> = Arc::new(move |files| {
            // A walk that outlives its vault (a switch, an exit) must not stamp the
            // next vault's trace.
            if stamp_guard.stopped() {
                return;
            }
            walk_startup.mark_walk_complete(files);
            // The walk clears the log and refills it, so the count is final here
            // and nothing else announces it. Only when there is something to say.
            if !walk_refusals.is_empty() {
                walk_done.re_emit();
            }
        });

        let (tree_attach, tree_detach, tree_claim) = (
            Arc::clone(&catch_up_gate),
            Arc::clone(&catch_up_gate),
            Arc::clone(&catch_up_gate),
        );
        let (tree_start, tree_failed, tree_complete) = (
            Arc::clone(&on_start),
            Arc::clone(&on_failed),
            Arc::clone(&on_complete),
        );
        let tree = TreeFeed::new(FeedConfig {
            vault: Arc::clone(&vault),
            index_db: serat_index::index_path(&index_dir_for(&root)),
            index_ready: Box::new(move || matches!(ready.status().state, IndexState::Ready { .. })),
            paths: tree_paths,
            gate: Arc::new(move || {
                tree_gate_fn();
            }),
            attach: Box::new(move || tree_attach.attach_tree()),
            detach: Box::new(move || tree_detach.detach_tree()),
            claim: Box::new(move || tree_claim.claim(true)),
            on_walk_failed: Box::new(move || tree_failed()),
            on_walk_start: Box::new(move || tree_start("tree")),
            on_walked: Box::new(move |entries| {
                // ADR-0015 section 2: once, on a thread of its own, from the one walk.
                let indexer = Arc::clone(&catch_up);
                let spawned = std::thread::Builder::new()
                    .name("serat-catch-up".to_owned())
                    .spawn(move || indexer.catch_up(&entries));
                if let Err(err) = spawned {
                    // The journal opened for this walk must not stay open: close it
                    // and owe a rescan, which is what the catch-up would have been.
                    eprintln!("serat: the open's catch-up could not start: {err}");
                    walk_failed_on_spawn.walk_failed();
                }
            }),
            on_walk_complete: Box::new(move |files| tree_complete(files)),
            on_stopped: Box::new(move || {
                events.emit_tree_status(&TreeStatus {
                    vault_id: stopped_id.clone(),
                    stopped: true,
                });
            }),
        });
        let rooted = Arc::clone(&self.startup);
        tree.on_root_sent(move |source| rooted.mark_root_sent(source));
        let editor = Editor::new(
            Arc::clone(&vault),
            vault_id.clone(),
            Arc::clone(&self.events),
        );
        // Each index snapshot: the status counts, and the tree's online-only marks.
        // Weak, because the publisher's observer holds the switcher.
        let (counting, marking) = (Arc::downgrade(&publisher), Arc::downgrade(&tree));
        switcher.on_snapshot(move |left_out| {
            if let Some(publisher) = counting.upgrade() {
                publisher.set_left_out(
                    u32::try_from(left_out.not_local.len()).unwrap_or(u32::MAX),
                    left_out.unread_notes,
                );
            }
            if let Some(tree) = marking.upgrade() {
                tree.set_not_local(&left_out.not_local);
            }
        });
        let live: Arc<dyn Live> = Arc::new(LiveBridge {
            tree: Arc::clone(&tree),
            editor: Arc::clone(&editor),
            indexer: Arc::clone(&indexer),
        });
        // ADR-0015 section 2 as amended (task #78): the catch-up window starts at the
        // wall-clock time taken immediately before the watcher is armed.
        indexer.window_opened(serat_index::rebuild::now_ms());
        #[cfg(test)]
        self.inject(FailAt::VaultThread, &root)?;
        let spawned = VaultThread::spawn_with(
            Arc::clone(&vault),
            move |stage| {
                if let Some(hook) = &stage_hook {
                    hook(stage);
                }
                match stage {
                    // Half of "vault usable": §3.4 will not call a vault usable while
                    // nothing is watching it, because every edit made in that window is
                    // lost silently.
                    Stage::WatcherRegistered => {
                        startup.mark_watcher(WatcherOutcome::Registered);
                        watcher_settled.set();
                    }
                    Stage::WatcherFailed => {
                        startup.mark_watcher(WatcherOutcome::Failed);
                        watcher_settled.set();
                    }
                }
            },
            Some(live),
        );
        #[cfg(test)]
        if let Some(hook) = &self.hooks.after_vault_spawn {
            hook(&vault_id);
        }
        let walk = spawned.map_err(|err| IpcError::Io {
            path: root.display().to_string(),
            message: format!("could not start the vault thread: {err}"),
        })?;

        // The open's own trigger (ADR-0015 section 2, FR-VLT-04): a vault reconciles what
        // changed while it was closed whether or not anything ever calls `open_tree`. It
        // stands aside for a tree stream, whose walk then serves both; the claim is
        // granted once.
        let bench_walk = self.boot.exit_after_walk;
        {
            let (vault, gate, claim) = (
                Arc::clone(&vault),
                Arc::clone(&gate),
                Arc::clone(&catch_up_gate),
            );
            let (indexer, on_start, on_failed, on_complete) = (
                Arc::clone(&indexer),
                Arc::clone(&on_start),
                Arc::clone(&on_failed),
                Arc::clone(&on_complete),
            );
            let spawned = std::thread::Builder::new()
                .name("serat-open-catch-up".to_owned())
                .spawn(move || {
                    let painted = gate();
                    if !claim.claim_standalone(painted, bench_walk) {
                        // Refused. If that is because the index was rebuilt, nothing
                        // else walks; the benchmark's `--exit-after-walk` still needs
                        // the walk mark (FR-VLT-01's baseline), so it gets a
                        // name-only walk, which feeds no catch-up.
                        if bench_walk
                            && !claim.claimed()
                            && !claim.tree_attached()
                            && let Some(files) = standalone_name_walk(&vault)
                        {
                            on_complete(files);
                        }
                        return;
                    }
                    let walked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        standalone_walk(&vault, &|| on_start("standalone"), &*on_failed)
                    }));
                    match walked {
                        Ok(Some((files, entries))) => {
                            on_complete(files);
                            indexer.catch_up(&entries);
                        }
                        // `standalone_walk` reported its own failure; a panic did not.
                        Ok(None) => {}
                        Err(_) => on_failed(),
                    }
                });
            if let Err(err) = spawned {
                eprintln!("serat: the open's catch-up could not start: {err}");
            }
        }

        self.startup.set_vault(Some(root.display().to_string()));

        // Read the state before publishing the handle, so the value returned is the one
        // the actor had at this moment rather than one that raced it.
        let index_state = publisher.status().state;

        #[cfg(test)]
        if let Some(hook) = &self.hooks.before_install {
            hook();
        }

        let installed = Arc::clone(&publisher);
        let previous = self.open_lock_mut().replace(OpenVault {
            vault,
            publisher,
            index: index_cell,
            indexer,
            switcher,
            index_handle,
            search,
            queries,
            checks,
            extraction,
            tree,
            editor,
            catch_up: catch_up_gate,
            hydrations: Arc::default(),
            walk,
        });
        // The vault that was open is closed cleanly, outside the lock.
        if let Some(previous) = previous {
            previous.shut_down(&self.detached);
        }
        attempt.commit();
        // Every status so far may have been sent while `index_status` still answered
        // with no vault: one more, after which it names this one (task #391).
        installed.re_emit();
        self.record_last_vault(&root);

        Ok(VaultOpened {
            root: root.display().to_string(),
            vault_id,
            index: index_state,
        })
    }

    fn switcher(
        &self,
        vault: &Arc<Vault>,
        root: &std::path::Path,
        tree: Arc<TreePaths>,
    ) -> std::io::Result<Arc<Switcher>> {
        let db = serat_index::index_path(&index_dir_for(root));
        #[cfg(test)]
        if let Some((hold, limit)) = self.hooks.record_load.clone() {
            let load = move |vault: &Vault| {
                hold(vault.root());
                crate::switcher::read_record(vault)
            };
            return Switcher::with_parts(
                Arc::clone(vault),
                db,
                tree,
                Box::new(serat_index::switcher::Corpus::from_index),
                (Box::new(load), limit),
            );
        }
        Switcher::new(Arc::clone(vault), db, tree)
    }

    /// `read_file`. FR-VLT-02.
    ///
    /// Reads the filesystem, never the index: the file is the truth (design goal 1),
    /// and the index may be mid-rebuild or absent entirely.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`], [`IpcError::NotFound`], [`IpcError::NotUtf8`] for
    /// a file that is not valid UTF-8 — deliberately not a lossy read — or
    /// [`IpcError::Io`].
    pub fn read_file(&self, args: ReadFileArgs) -> Result<FileContents, IpcError> {
        let path = Self::vault_path(&args.path)?;
        let (vault, switcher, queue) = {
            let guard = self.open_lock();
            let open = guard.as_ref().ok_or_else(Self::not_open)?;
            (
                Arc::clone(&open.vault),
                Arc::clone(&open.switcher),
                open.walk.queue(),
            )
        };
        #[cfg(test)]
        self.slow_read_seam(path.as_str());
        // Never downloads: `hydrate` does that (ADR-0018 item 10).
        let loaded = vault.read(&path).map_err(from_vault_error)?;
        // A note the disk refused has just been read, whatever its bytes are: the vault
        // thread indexes it, so it is no longer listed as refused (#404).
        if switcher.is_not_readable(path.as_str()) {
            queue.push(path.clone());
        }

        let text = String::from_utf8(loaded.bytes).map_err(|_| IpcError::NotUtf8 {
            path: path.to_string(),
        })?;

        Ok(FileContents {
            path: path.to_string(),
            text,
            hash: loaded.meta.hash.to_hex(),
            mtime_ms: loaded.meta.mtime_ms,
            bytes: loaded.meta.size,
        })
    }

    #[cfg(test)]
    fn slow_read_seam(&self, path: &str) {
        let slow = self
            .slow_read
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some((slow_path, hold)) = slow
            && slow_path == path
        {
            std::thread::sleep(hold);
        }
    }

    /// `asset_info`. FR-BIN-01, FR-BIN-11, FR-BIN-12. A vault operation, not an
    /// index read: it works before the index is `Ready`.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`] for a spelling `VaultPath` refuses,
    /// [`IpcError::VaultNotFound`] with no vault open, [`IpcError::NotFound`] for
    /// everything else (a refusal carries no detail).
    pub fn asset_info(&self, args: AssetArgs) -> Result<AssetInfo, IpcError> {
        let path = Self::vault_path(&args.path)?;
        let vault = self.vault()?;
        crate::asset::info(&vault, &path)
    }

    /// Run `op`, which may download `path`, and if the file was online-only queue it for
    /// indexing: Serat does not wait for a watcher event after its own download
    /// (ADR-0018 C6).
    fn downloading<T>(
        &self,
        path: &VaultPath,
        op: impl FnOnce() -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let (vault, queue) = {
            let guard = self.open_lock();
            let open = guard.as_ref().ok_or_else(Self::not_open)?;
            (Arc::clone(&open.vault), open.walk.queue())
        };
        let was_not_local = vault.locality(path).ok().flatten() == Some(false);
        let done = op()?;
        if was_not_local {
            #[cfg(test)]
            if let Some(hook) = &self.hooks.after_download {
                hook();
            }
            // The watcher's own queue: the vault thread indexes it, and the open does not
            // wait for a commit.
            queue.push(path.clone());
        }
        Ok(done)
    }

    /// `not_local_list`. FR-VLT-12. An index read; `limit` is cut to
    /// [`NOT_LOCAL_LIST_MAX`].
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn not_local_list(
        &self,
        args: NotLocalListArgs,
    ) -> Result<IndexRead<NotLocalList>, IpcError> {
        let (root, state, _, _) = self.read_context()?;
        let limit = args.limit.min(NOT_LOCAL_LIST_MAX);
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            None,
            |reader| {
                reader
                    .not_local_page(args.offset, limit)
                    .map(crate::reads::map_not_local)
            },
        ))
    }

    /// `unread_notes_list`. US-05, FR-NAV-01, FR-VLT-01. An index read; `limit` is cut to
    /// [`UNREAD_NOTES_LIST_MAX`]. Opens no note and downloads nothing.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn unread_notes_list(
        &self,
        args: UnreadNotesListArgs,
    ) -> Result<IndexRead<UnreadNotesList>, IpcError> {
        let (root, state, _, _) = self.read_context()?;
        let limit = args.limit.min(UNREAD_NOTES_LIST_MAX);
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            None,
            |reader| {
                reader
                    .unread_notes_page(args.offset, limit)
                    .map(crate::reads::map_unread_notes)
            },
        ))
    }

    /// `hydrate`: download one online-only file (ADR-0018 brief C). Blocks until the
    /// download ends or is cancelled, so it belongs on the blocking pool.
    ///
    /// # Errors
    ///
    /// As [`crate::ipc::HydrateArgs`] lists.
    pub fn hydrate(&self, args: HydrateArgs) -> Result<Hydrated, IpcError> {
        let path = Self::vault_path(&args.path)?;
        let (vault, queue, hydrations, vault_id) = {
            let guard = self.open_lock();
            let open = guard.as_ref().ok_or_else(Self::not_open)?;
            (
                Arc::clone(&open.vault),
                open.walk.queue(),
                Arc::clone(&open.hydrations),
                open.publisher.vault_id().to_owned(),
            )
        };
        let not_found = || IpcError::NotFound {
            path: path.to_string(),
        };
        if path
            .parent()
            .is_some_and(|p| vault.ignore_rules().is_ignored_dir_chain(p))
        {
            return Err(not_found());
        }
        let absolute = vault.resolve(&path).map_err(from_vault_error)?;
        let meta = std::fs::symlink_metadata(absolute)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .ok_or_else(not_found)?;
        // A placeholder's metadata holds the whole file's size; 0 claims none.
        let total_bytes = Some(meta.len()).filter(|&size| size > 0);
        let locality = vault.locality(&path).map_err(from_vault_error)?;
        if locality == Some(false) {
            #[cfg(test)]
            let hook = self.hooks.hydrate_chunk.clone();
            #[cfg(not(test))]
            let hook = None;
            let events = Arc::clone(&self.events);
            // Runs when the read ends, even one cancelled long ago: a file that has
            // arrived is queued (C6).
            let ended = {
                let (vault, path, queue) = (Arc::clone(&vault), path.clone(), Arc::clone(&queue));
                #[cfg(test)]
                let after_download = self.hooks.after_download.clone();
                move || {
                    #[cfg(test)]
                    if let Some(hook) = &after_download {
                        hook();
                    }
                    if vault.locality(&path).is_ok_and(|now| now != Some(false)) {
                        queue.push(path);
                    }
                }
            };
            hydrations.run(&vault, &path, hook, ended, |bytes_so_far, done| {
                events.emit_hydrating(&HydrationProgress {
                    vault_id: vault_id.clone(),
                    path: path.to_string(),
                    bytes_so_far: Some(bytes_so_far),
                    total_bytes,
                    done,
                });
            })?;
            if vault.locality(&path).map_err(from_vault_error)? == Some(false) {
                return Err(IpcError::NotLocal {
                    path: path.to_string(),
                });
            }
        }
        let (_, size) = vault.stat(&path).map_err(from_vault_error)?;
        // Queued, never indexed here (C6); a download queued itself above. A file found
        // local already is queued in case its row has not caught up; without a signal
        // there is no such row.
        if locality == Some(true) {
            queue.push(path);
        }
        Ok(Hydrated { size })
    }

    /// `hydrate_cancel`: stop waiting for the downloads of one path. Best effort.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`] for a bad path; [`IpcError::VaultNotFound`] with
    /// no vault open.
    pub fn hydrate_cancel(&self, args: HydrateArgs) -> Result<(), IpcError> {
        let path = Self::vault_path(&args.path)?;
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        open.hydrations.cancel(&path);
        Ok(())
    }

    /// `read_asset_range`, ADR-0017 section Fallback. Raw bytes, at most 1,000 KiB.
    ///
    /// # Errors
    ///
    /// As [`AppState::asset_info`], plus [`IpcError::Io`] if the read fails.
    pub fn read_asset_range(&self, args: ReadAssetRangeArgs) -> Result<Vec<u8>, IpcError> {
        let path = Self::vault_path(&args.path)?;
        let vault = self.vault()?;
        crate::asset::read_range(
            &vault,
            &self.asset_budget,
            &path,
            args.start,
            args.len,
            args.if_match.as_deref(),
        )
    }

    /// The `serat-asset` scheme's entry point: the open vault, if any, answered
    /// by [`crate::asset::handle`]. No vault open is a 404, never a panic.
    pub(crate) fn serve_asset(
        &self,
        platform: crate::nav_guard::Platform,
        request: &tauri::http::Request<Vec<u8>>,
    ) -> crate::asset::Reply {
        let vault = self.vault().ok();
        crate::asset::handle(vault.as_deref(), &self.asset_budget, platform, request)
    }

    /// `write_file`. FR-VLT-02, FR-VLT-03.
    ///
    /// Rule 3 then rule 4 then the write, in that order: an extension check is free and
    /// a stale check costs a read, so refusing a `.pdf` must not first read it.
    ///
    /// # Errors
    ///
    /// [`IpcError::NotWritable`] for anything that is not `.md` (FR-BIN-19, threat
    /// T-06); [`IpcError::StaleHash`] when the optimistic lock fails, which is an
    /// expected outcome and not a fault (§6.1, §9.1); [`IpcError::NotFound`] when a
    /// caller holding a hash finds the file gone; otherwise as `serat-vault`.
    pub fn write_file(&self, args: WriteFileArgs) -> Result<FileWritten, IpcError> {
        let path = Self::vault_path(&args.path)?;

        // Rule 3, which defers to `serat_core::VaultPath::is_markdown()` — `.md` or
        // `.markdown` — rather than restating it. One definition of what a note is: a
        // `README.markdown` is walked, indexed and readable through `read_file`, so
        // refusing to save it would be a bug on the C-01 side rather than a guard on
        // the T-06 side. (code-reviewer's D3 finding; the contract now says this.)
        if !path.is_markdown() {
            return Err(IpcError::NotWritable {
                path: path.to_string(),
            });
        }

        // Rule 4's argument, checked before any I/O: a `base_hash` that is not 64 hex
        // digits is a client bug, and the contract gives it its own variant precisely
        // so it is not reported as a conflict with a writer who does not exist.
        let base_hash = args
            .base_hash
            .as_deref()
            .map(ContentHash::from_hex)
            .transpose()
            .map_err(from_vault_error)?;

        // The open-vault lock is held shared for the write and the submit, so that
        // `close_vault` (which takes it exclusively) cannot close the index between a
        // write that reached disk and its submit: the last save is always submitted
        // before the clean-close marker is set.
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        let vault = &open.vault;

        // Rule 4 — the optimistic lock of §6.1 step 2, checked by the vault under its
        // per-path lock so no other in-process writer can land between the check and
        // the rename (ADR-0016 §2). `None` asserts the file does not exist.
        let expect = base_hash.map_or(serat_vault::Expect::Absent, serat_vault::Expect::Hash);
        let wrote = vault
            .write_atomic_if(&path, expect, args.text.as_bytes())
            .map_err(from_vault_error)?;

        // §3.1.1's save path, steps 2-4: submit the note to the index writer with no
        // watcher and no debounce. Fire-and-forget by construction -- `submit_to_index`
        // never calls `flush()` (§2.2: a barrier here would put the index back on the
        // keystroke path, design goal 2) -- so this can only add work, never latency
        // or a new way for `write_file` to fail. "Saved" and "indexed" stay two
        // different facts: the command answers for the vault write below, and
        // `index.changed` is how a caller learns the rest.
        self.submit_to_index(open, &path);

        // Hash, mtime and size come from the write itself (ADR-0015 §2): the mtime was
        // statted right after the rename under the path lock, never from a later read
        // that an external write could have moved past the hash.
        Ok(FileWritten {
            path: path.to_string(),
            hash: wrote.hash.to_hex(),
            mtime_ms: wrote.mtime_ms,
            bytes: wrote.size,
        })
    }

    /// `index_status`. NFR-PRF-01, NFR-REL-02.
    ///
    /// Never blocks and never touches SQLite. With no vault open it reports
    /// [`IndexState::Opening`] against an empty vault id, which is what "not known yet"
    /// is for.
    #[must_use]
    pub fn index_status(&self) -> IndexStatus {
        match self.open_lock().as_ref() {
            Some(open) => IndexStatus {
                root: Some(open.vault.root().display().to_string()),
                ..open.publisher.status()
            },
            None => IndexStatus {
                vault_id: String::new(),
                state: IndexState::Opening { reason: None },
                since_process_start_ms: self.startup.elapsed_ms() as u64,
                refused_names: None,
                wal_pinned_bytes: None,
                index_check_problems: None,
                not_local: None,
                behind: None,
                unread_notes: None,
                extraction: None,
                root: None,
            },
        }
    }

    /// `get_ui_settings`. FR-PLT-05. The front end's slice of the settings file.
    #[must_use]
    pub fn get_ui_settings(&self) -> UiSettings {
        let settings = self.lock_settings();
        UiSettings {
            theme: settings.ui.theme,
            live_preview: settings.editor.live_preview,
            keybindings: settings
                .keybindings
                .iter()
                .map(|(command_id, key)| KeybindingOverride {
                    command_id: command_id.clone(),
                    key: (!key.is_empty()).then(|| key.clone()),
                })
                .collect(),
        }
    }

    /// `set_live_preview`. FR-EDT-10, FR-PLT-05.
    ///
    /// # Errors
    ///
    /// [`IpcError::Io`] if the settings file cannot be written; nothing changes then.
    pub fn set_live_preview(&self, args: SetLivePreviewArgs) -> Result<(), IpcError> {
        self.update_settings(|settings| {
            settings.editor.live_preview = args.enabled;
            Ok(())
        })
    }

    /// The stored theme: what the window is built with.
    #[must_use]
    pub fn ui_theme(&self) -> ThemeSetting {
        self.lock_settings().ui.theme
    }

    /// Run `apply` with the stored theme, one caller at a time, so that concurrent
    /// `set_ui_theme` calls cannot leave the window on an older value than the file.
    ///
    /// Not the settings lock: `apply` waits on the main thread, which takes that lock.
    /// Call it off the main thread.
    pub fn apply_ui_theme(&self, apply: impl FnOnce(ThemeSetting)) {
        let _turn = self
            .theme_apply
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply(self.ui_theme());
    }

    /// `set_ui_theme`. NFR-USE-03, US-38.
    ///
    /// # Errors
    ///
    /// [`IpcError::Io`] if the settings file cannot be written; nothing changes then.
    pub fn set_ui_theme(&self, args: SetUiThemeArgs) -> Result<(), IpcError> {
        self.update_settings(|settings| {
            settings.ui.theme = args.theme;
            Ok(())
        })
    }

    /// `set_keybinding`. FR-PLT-05.
    ///
    /// # Errors
    ///
    /// [`IpcError::Io`] for an empty, over-long or control-character id or key (a client
    /// bug; the contract has no closer variant), or if the file cannot be written.
    pub fn set_keybinding(&self, args: SetKeybindingArgs) -> Result<(), IpcError> {
        let bad = |what: &str| IpcError::Io {
            path: args.command_id.chars().take(MAX_BINDING_TEXT).collect(),
            message: format!("{what} is not acceptable"),
        };
        let valid = |text: &str| {
            !text.is_empty()
                && text.chars().count() <= MAX_BINDING_TEXT
                && !text.chars().any(char::is_control)
        };
        if !valid(&args.command_id) || args.command_id.chars().any(char::is_whitespace) {
            return Err(bad("the command id"));
        }
        if let KeybindingChange::Set { key } = &args.change
            && !valid(key)
        {
            return Err(bad("the key"));
        }
        self.update_settings(|settings| {
            match &args.change {
                KeybindingChange::Set { key } => {
                    settings
                        .keybindings
                        .insert(args.command_id.clone(), key.clone());
                }
                KeybindingChange::Unbind => {
                    settings
                        .keybindings
                        .insert(args.command_id.clone(), String::new());
                }
                KeybindingChange::Reset => {
                    settings.keybindings.remove(&args.command_id);
                }
            }
            Ok(())
        })
    }

    /// Apply `change` to a copy, write it, and only then keep it: a failed write leaves
    /// memory and file agreeing on the old value.
    fn update_settings(
        &self,
        change: impl FnOnce(&mut Settings) -> Result<(), IpcError>,
    ) -> Result<(), IpcError> {
        let mut guard = self.lock_settings();
        #[cfg(test)]
        {
            // Copied out first: the seam's own mutex is not held through the sleep.
            let seam = self
                .slow_settings_write
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some((hold, taken)) = seam {
                let _ = taken.send(());
                std::thread::sleep(hold);
            }
        }
        let mut next = guard.clone();
        change(&mut next)?;
        if let Some(path) = &self.settings_path {
            next.save_to(path).map_err(|message| IpcError::Io {
                path: path.display().to_string(),
                message,
            })?;
        }
        *guard = next;
        Ok(())
    }

    fn lock_settings(&self) -> std::sync::MutexGuard<'_, Settings> {
        self.settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `gitignore_offer_status`. NFR-CMP-04. See [`crate::gitignore`].
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn gitignore_offer_status(&self) -> Result<GitignoreOffer, IpcError> {
        let vault = self.vault()?;
        Ok(crate::gitignore::status(&vault))
    }

    /// `append_gitignore_entry`: the single named exception to T-06. Takes no path.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open; [`IpcError::Io`] as
    /// [`crate::gitignore::append`].
    pub fn append_gitignore_entry(&self) -> Result<GitignoreAppended, IpcError> {
        let vault = self.vault()?;
        crate::gitignore::append(&vault)
    }

    /// `decline_gitignore_offer`. Writes only inside `.serat/`.
    ///
    /// # Errors
    ///
    /// As [`AppState::append_gitignore_entry`].
    pub fn decline_gitignore_offer(&self) -> Result<(), IpcError> {
        let vault = self.vault()?;
        crate::gitignore::decline(&vault)
    }

    /// `search`. FR-NAV-02, FR-STR-03, FR-BIN-02. Answers `NotReady` rather than
    /// waiting (rule 1). Limits are the core's: `Reader::search` clamps (#15 ruling).
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn search(&self, args: SearchArgs) -> Result<IndexRead<SearchOutcome>, IpcError> {
        let (root, state, search, vault) = self.read_context()?;
        // After the statement and outside SQLite; `Vault::stat` keeps containment.
        // Bounded by a deadline, and abandoned if a newer search has begun.
        let raw = |path: &str| match Self::vault_path(path)
            .ok()
            .and_then(|path| vault.stat(&path).ok())
        {
            Some((mtime, size)) => crate::reads::StatResult::Got(mtime, size),
            None => crate::reads::StatResult::Failed,
        };
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            Some(&search),
            |reader| {
                reader
                    .search(&args.query, args.offset, args.limit)
                    .map(|outcome| {
                        let before = search.generation.load(std::sync::atomic::Ordering::SeqCst);
                        let stat = crate::reads::budgeted_stat(
                            crate::reads::STAT_DEADLINE,
                            || {
                                search.generation.load(std::sync::atomic::Ordering::SeqCst)
                                    != before
                            },
                            raw,
                        );
                        crate::reads::map_outcome(outcome, &stat)
                    })
            },
        ))
    }

    /// `backlinks`. FR-NAV-04.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`] for a bad path; [`IpcError::VaultNotFound`] with
    /// no vault open.
    pub fn backlinks(&self, args: NotePathArgs) -> Result<IndexRead<Vec<Backlink>>, IpcError> {
        let path = Self::vault_path(&args.path)?;
        #[cfg(test)]
        self.slow_read_seam(path.as_str());
        let (root, state, _, _) = self.read_context()?;
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            None,
            |reader| {
                reader
                    .backlinks(path.as_str())
                    .map(|links| links.into_iter().map(crate::reads::map_backlink).collect())
            },
        ))
    }

    /// `resolve_links`. FR-EDT-03, NFR-CMP-01. One batch, one answer per target, in
    /// request order. Never waits for the index: before `Ready` it answers from the
    /// tree (`via: Tree`).
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn resolve_links(&self, args: &ResolveLinksArgs) -> Result<Vec<LinkResolution>, IpcError> {
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        let root = open.vault.root().to_path_buf();
        let state = open.publisher.status().state;
        let switcher = Arc::clone(&open.switcher);
        drop(guard);
        Ok(crate::reads::resolve_links(
            state,
            &root,
            &args.source_path,
            &args.targets,
            || switcher.tree_resolver(),
        ))
    }

    /// `note_anchors`. FR-EDT-03, FR-NAV-04. The headings and block ids of one note.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`] for a bad path; [`IpcError::VaultNotFound`] with
    /// no vault open; [`IpcError::NotFound`] when the `Ready` index has no note at the
    /// path.
    pub fn note_anchors(&self, args: NotePathArgs) -> Result<IndexRead<NoteAnchors>, IpcError> {
        let path = Self::vault_path(&args.path)?;
        let (root, state, _, _) = self.read_context()?;
        match crate::reads::read_when_ready(state, &root, None, |reader| {
            reader.note_anchors(path.as_str())
        }) {
            IndexRead::Ready { value: Some(found) } => Ok(IndexRead::Ready {
                value: crate::reads::map_anchors(found),
            }),
            IndexRead::Ready { value: None } => Err(IpcError::NotFound { path: args.path }),
            IndexRead::NotReady { state } => Ok(IndexRead::NotReady { state }),
        }
    }

    /// `type_registry`. FR-EDT-05, FR-STR-01, FR-STR-02. The declarations in force.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open.
    pub fn type_registry(&self) -> Result<IndexRead<TypeRegistry>, IpcError> {
        #[cfg(test)]
        self.slow_read_seam(crate::ipc::TYPE_REGISTRY_COMMAND);
        let (root, state, _, _) = self.read_context()?;
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            None,
            |reader| reader.type_registry().map(crate::reads::map_type_registry),
        ))
    }

    /// `note_warnings`. FR-STR-01, FR-STR-02, US-09. What the note's type says is wrong
    /// with it, as last indexed. `None` when the index has not read the note. A type
    /// being re-coerced is [`crate::ipc::TypeCheck::Updating`], not an error.
    ///
    /// # Errors
    ///
    /// [`IpcError::PathEscapesVault`] for a bad path; [`IpcError::VaultNotFound`] with
    /// no vault open.
    pub fn note_warnings(
        &self,
        args: NotePathArgs,
    ) -> Result<IndexRead<Option<NoteWarnings>>, IpcError> {
        let path = Self::vault_path(&args.path)?;
        #[cfg(test)]
        self.slow_read_seam(path.as_str());
        let (root, state, _, _) = self.read_context()?;
        Ok(crate::reads::read_when_ready(
            state,
            &root,
            None,
            |reader| {
                reader
                    .note_check(path.as_str())
                    .map(|found| found.map(crate::reads::map_note_check))
            },
        ))
    }

    /// The root, the last published index state and the query service, read without
    /// blocking.
    pub(crate) fn query_context(
        &self,
    ) -> Result<(PathBuf, IndexState, Arc<crate::query::QueryService>), IpcError> {
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        Ok((
            open.vault.root().to_path_buf(),
            open.publisher.status().state,
            Arc::clone(&open.queries),
        ))
    }

    /// The root, the last published index state and the search slot, read without blocking.
    fn read_context(
        &self,
    ) -> Result<
        (
            PathBuf,
            IndexState,
            Arc<crate::reads::SearchSlot>,
            Arc<Vault>,
        ),
        IpcError,
    > {
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(|| IpcError::VaultNotFound {
            path: String::new(),
        })?;
        Ok((
            open.vault.root().to_path_buf(),
            open.publisher.status().state,
            Arc::clone(&open.search),
            Arc::clone(&open.vault),
        ))
    }

    /// `create_folder`. FR-VLT-11, NFR-SEC-06. See [`crate::folder`].
    ///
    /// # Errors
    ///
    /// As [`crate::folder::create_folder`], plus [`IpcError::VaultNotFound`] with no
    /// vault open.
    pub fn create_folder(&self, args: CreateFolderArgs) -> Result<FolderCreated, IpcError> {
        crate::folder::create_folder(&*self.vault()?, &args.path)
    }

    /// `refused_names`. FR-VLT-01, design goal 5.
    ///
    /// The list behind `IndexStatus::refused_names`: a read of the open vault's
    /// refusal log as it stands, ordered by path in byte order (the log is a
    /// `BTreeMap`), one entry per distinct path, at most [`REFUSED_NAMES_CAP`]. It
    /// never triggers a walk and never waits. Empty with no vault open. Entries
    /// leave only at the next walk, which clears the log, so the list may name a file
    /// that has since been deleted -- it is a report, never a path a command acts on.
    #[must_use]
    pub fn refused_names(&self) -> Vec<RefusedName> {
        let Some(vault) = self.vault().ok() else {
            return Vec::new();
        };
        vault
            .refusals()
            .snapshot()
            .into_iter()
            .take(REFUSED_NAMES_CAP as usize)
            .map(|refusal| RefusedName {
                path: refusal.path,
                reason: refusal.reason,
            })
            .collect()
    }

    /// `open_tree`. FR-VLT-01, FR-VLT-04. See [`crate::tree_stream`].
    ///
    /// Replaces any earlier stream and starts this one from the root. Returns at once;
    /// the index read, the walk and everything after them run on threads of their own.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open; [`IpcError::Io`] if the
    /// operating system refuses a thread.
    pub fn open_tree(&self, send: TreeSender) -> Result<(), IpcError> {
        self.startup.mark_tree_asked();
        self.tree()?.open(send).map_err(|err| IpcError::Io {
            path: String::new(),
            message: format!("could not start the tree thread: {err}"),
        })
    }

    /// `mark_tree`. NFR-PRF-01, ADR-0015 §3. A mark the stream has not earned (the
    /// front end claims a paint of a message Rust never sent) is counted and ignored;
    /// see [`TreeFeed::mark`]. With no vault open there is nothing to mark.
    pub fn mark_tree(&self, args: &MarkTreeArgs) {
        if let Ok(tree) = self.tree() {
            tree.mark(args, self.startup.elapsed_ms());
            // The cold start's tree term is the stream's own recorded first screen, never
            // a second clock reading (task #141, ADR-0015 section 5).
            if let Some(ms) = tree.marks().first_screen_ms {
                self.startup
                    .mark_tree_first_screen(ms, args.root_applied_ms, args.sent_ms);
            }
        }
    }

    /// The tree marks recorded for the open vault. `None` with no vault open.
    #[must_use]
    pub fn tree_marks(&self) -> Option<TreeMarks> {
        self.tree().ok().map(|tree| tree.marks())
    }

    /// `note_opened`. FR-VLT-05. See [`Editor::note_opened`].
    ///
    /// # Errors
    ///
    /// As [`Editor::note_opened`], plus [`IpcError::VaultNotFound`] with no vault open.
    pub fn note_opened(&self, args: &NoteBufferArgs) -> Result<(), IpcError> {
        self.editor()?.note_opened(args)?;
        // A note counts as opened when an editor pane reports it (architecture 9.2):
        // this is the frecency signal for the switcher.
        if let Some(open) = self.open_lock().as_ref() {
            open.switcher.note_opened(&args.path);
        }
        Ok(())
    }

    /// `switcher_query`. FR-NAV-01, FR-EDT-03, NFR-PRF-06. Never fails and never waits
    /// for the index: before it is `Ready` the answer comes from the tree's paths
    /// (`corpus: Tree`), and with no vault open it is empty.
    #[must_use]
    pub fn switcher_query(&self, args: &SwitcherQueryArgs) -> SwitcherResults {
        let switcher = self
            .open_lock()
            .as_ref()
            .map(|open| Arc::clone(&open.switcher));
        match switcher {
            Some(switcher) => switcher.query(args),
            None => SwitcherResults {
                seq: args.seq,
                corpus: crate::ipc::SwitcherCorpus::Tree,
                items: Vec::new(),
                discarded: false,
            },
        }
    }

    /// `note_closed`. Nothing to release with no vault open.
    pub fn note_closed(&self, args: &NoteBufferArgs) {
        if let Ok(editor) = self.editor() {
            editor.note_closed(args);
        }
    }

    /// `save_patch`. FR-VLT-03, NFR-REL-01, C-04; ADR-0016 §2.
    ///
    /// The write is [`Vault::write_patch`]. A save is a write like `write_file`'s, so it
    /// is submitted to the index the same way afterwards (§3.1.1).
    ///
    /// # Errors
    ///
    /// As [`Editor::save_patch`], plus [`IpcError::VaultNotFound`] with no vault open.
    pub fn save_patch(&self, args: &SavePatchArgs) -> Result<FileWritten, IpcError> {
        // Shared for the write and the submit; see `write_file`.
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        serat_vault::phases::mark("app.open_lock");
        let (path, written) = open.editor.save_patch(args)?;
        self.submit_to_index(open, &path);
        serat_vault::phases::mark("app.submit_to_index");
        Ok(written)
    }

    /// `request_external_diff`. FR-VLT-05. See [`Editor::request_external_diff`].
    ///
    /// # Errors
    ///
    /// As [`Editor::request_external_diff`], plus [`IpcError::VaultNotFound`] with no
    /// vault open.
    pub fn request_external_diff(
        &self,
        args: &NoteBufferArgs,
    ) -> Result<Option<ExternalChange>, IpcError> {
        let editor = self.editor()?;
        match VaultPath::new(&args.path) {
            Ok(path) => self.downloading(&path, || editor.request_external_diff(args)),
            Err(_) => editor.request_external_diff(args),
        }
    }

    /// `rebase_buffer`. FR-VLT-05. See [`Editor::rebase_buffer`].
    ///
    /// # Errors
    ///
    /// As [`Editor::rebase_buffer`], plus [`IpcError::VaultNotFound`] with no vault
    /// open.
    pub fn rebase_buffer(&self, args: &RebaseBufferArgs) -> Result<Vec<Patch>, IpcError> {
        let editor = self.editor()?;
        match VaultPath::new(&args.path) {
            Ok(path) => self.downloading(&path, || editor.rebase_buffer(args)),
            Err(_) => editor.rebase_buffer(args),
        }
    }

    fn tree(&self) -> Result<Arc<TreeFeed>, IpcError> {
        self.open_lock()
            .as_ref()
            .map(|open| Arc::clone(&open.tree))
            .ok_or_else(|| IpcError::VaultNotFound {
                path: String::new(),
            })
    }

    fn editor(&self) -> Result<Arc<Editor>, IpcError> {
        self.open_lock()
            .as_ref()
            .map(|open| Arc::clone(&open.editor))
            .ok_or_else(|| IpcError::VaultNotFound {
                path: String::new(),
            })
    }

    /// `mark_first_paint`. NFR-PRF-01, NFR-PRF-08 (F-397, task #113).
    ///
    /// Moved out of `commands.rs` for the reason every other command's logic already
    /// lives here (module doc): so the call site is assertable without a running
    /// application. `commands::mark_first_paint` cannot be driven directly —
    /// `tauri::State` has no public constructor outside the framework, and
    /// `tauri::test`'s `MockRuntime` crashes on this toolchain (F-345) — which is
    /// exactly how the F-377 guard shipped with its own call site untested: every
    /// `f_377_*` test drives [`Startup::mark_first_paint`] directly, and a call site
    /// that discarded its arguments and passed a hardcoded constant left all of them
    /// green. This method is what a test can drive; `commands::mark_first_paint` is
    /// now the one-line delegate the module doc always asked for.
    ///
    /// # Errors
    ///
    /// [`PaintEvidenceRejected`], as [`startup::validate_paint_evidence`] and
    /// [`Startup::mark_first_paint`].
    pub fn mark_first_paint(
        &self,
        first_contentful_paint_ms: Option<f64>,
        raf1_ms: f64,
        raf2_ms: f64,
        points: PaintPoints,
    ) -> Result<f64, PaintEvidenceRejected> {
        self.mark_first_paint_reporting(
            first_contentful_paint_ms,
            raf1_ms,
            raf2_ms,
            points,
            &|line| eprintln!("{line}"),
        )
    }

    /// [`AppState::mark_first_paint`] with the rejection line sent to `sink` (task #178).
    /// The line is printed only when the trace env is set, so a user's session prints
    /// nothing; the rejection is returned to the page either way.
    pub(crate) fn mark_first_paint_reporting(
        &self,
        first_contentful_paint_ms: Option<f64>,
        raf1_ms: f64,
        raf2_ms: f64,
        points: PaintPoints,
        sink: &dyn Fn(&str),
    ) -> Result<f64, PaintEvidenceRejected> {
        let marked = startup::validate_paint_evidence(first_contentful_paint_ms, raf1_ms, raf2_ms)
            .and_then(|evidence| self.startup.mark_first_paint(evidence, raf2_ms, points));
        if let Err(rejected) = &marked
            && self.boot.trace.is_some()
        {
            startup::report_rejection(sink, self.startup.elapsed_ms(), rejected);
        }
        marked?;
        Ok(self.startup.elapsed_ms())
    }

    // -- settings -----------------------------------------------------------

    /// The note to restore for the open vault: `--open` if given, else the settings
    /// file's memory of this vault.
    ///
    /// # The fallback does not apply to a benchmark run
    ///
    /// Under `--exit-after-ready` only `--open` is consulted, and the settings file is
    /// ignored entirely. The fallback is right for a user and dangerous for a budget
    /// job: the settings file is per-machine state, so a job that omitted `--open`
    /// would start passing on any developer machine that had once run the application
    /// interactively, while still failing in clean CI. The local pass is the
    /// reassuring one — somebody sees green and reports a number — which makes it the
    /// flattering-number failure in its purest form (P0 finding F-169).
    ///
    /// Refused here rather than by convention in the harness, because a convention
    /// holds until the first person who does not know about it.
    #[must_use]
    pub fn note_to_open(&self) -> Option<String> {
        if let Some(open) = self.boot.open.clone() {
            return Some(open);
        }
        if self.boot.exit_after_ready {
            return None;
        }
        let root = self.vault_root()?;
        self.settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_open_for(&root)
            .map(ToOwned::to_owned)
    }

    /// Remember the open note and write the settings file, if that changes anything:
    /// restoring the remembered note must not rewrite a file whose bad values the
    /// user has just been told about (task #263).
    ///
    /// Never on the critical path: the shell calls this after the vault is usable, and
    /// on shutdown. A failure is returned for logging and changes nothing.
    ///
    /// # Errors
    ///
    /// The filesystem's complaint, as a sentence.
    pub fn remember_open(&self, note: &str) -> Result<(), String> {
        let Some(root) = self.vault_root() else {
            return Ok(());
        };
        let settings = {
            let mut settings = self
                .settings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = settings.clone();
            settings.remember_open(&root, note);
            if *settings == before {
                return Ok(());
            }
            settings.clone()
        };
        match &self.settings_path {
            Some(path) => settings.save_to(path),
            None => Ok(()),
        }
    }

    /// Remember `root` as the vault to reopen at launch (task #151), on every successful
    /// open and not only when a note is remembered. A benchmark run never touches the
    /// user's settings, an unchanged value is not rewritten, and a failed write is logged
    /// and changes nothing: the open already succeeded.
    fn record_last_vault(&self, root: &std::path::Path) {
        if self.boot.exit_after_ready || self.boot.exit_after_walk {
            return;
        }
        let shown = root.display().to_string();
        let settings = {
            let mut settings = self.lock_settings();
            if settings.last_vault.as_deref() == Some(shown.as_str()) {
                return;
            }
            settings.last_vault = Some(shown);
            settings.clone()
        };
        if let Some(path) = &self.settings_path
            && let Err(problem) = settings.save_to(path)
        {
            eprintln!("serat: settings not saved: {problem}");
        }
    }

    /// The vault to open at launch when `--vault` was not given (task #151): the remembered
    /// one, unless a look into its folder succeeds and finds nothing. `None` otherwise,
    /// silently: a vault that moved is "no vault", not an error. Never under
    /// `--exit-after-ready` or `--exit-after-walk` (a measurement opens only what it was
    /// told to), and never when `--vault` was given.
    ///
    /// A folder that was open before holds at least `.serat/`, so an empty one is most
    /// likely the mount point of a drive that is not connected, and a note written into it
    /// would be hidden once the drive is (task #464; FR-VLT-01, NFR-REL-01, US-01;
    /// architecture §3.4, gap a). It is left like a missing one: `last_vault` stays and
    /// nothing is written. An error, at opening the folder or at its first entry, shows
    /// nothing about what it holds: it is opened if it is still a directory, and the index
    /// says why it is unavailable. A folder the user picks is opened whatever it holds.
    #[cfg(test)]
    fn launch_last_vault(&self) -> Option<PathBuf> {
        match self.remembered_at_launch() {
            Remembered::Opens(path) => Some(path),
            Remembered::Nothing | Remembered::Left(_) => None,
        }
    }

    fn remembered_at_launch(&self) -> Remembered {
        if self.boot.vault.is_some() || self.boot.exit_after_ready || self.boot.exit_after_walk {
            return Remembered::Nothing;
        }
        self.look_at_remembered()
    }

    /// The one look that launch and *Try again* both take: at the first entry, not a
    /// listing. It can hang on a dead share, so no lock is held for it.
    fn look_at_remembered(&self) -> Remembered {
        let last = self.lock_settings().last_vault.clone();
        // An empty path, from a hand edit of the file, names no folder.
        let Some(remembered) = last.filter(|path| !path.is_empty()) else {
            return Remembered::Nothing;
        };
        let path = PathBuf::from(&remembered);
        #[cfg(test)]
        let look = match &self.hooks.look {
            Some(hook) => hook(&path),
            None => first_entry(&path),
        };
        #[cfg(not(test))]
        let look = first_entry(&path);
        let opens = match look {
            Ok(Some(Ok(()))) => true,
            Ok(None) => false,
            Err(_) | Ok(Some(Err(_))) => path.is_dir(),
        };
        if opens {
            Remembered::Opens(path)
        } else {
            Remembered::Left(remembered)
        }
    }

    /// `open_last_vault`, *Try again* on the start screen (task #464; FR-VLT-01,
    /// NFR-USE-02, US-01; ADR-0012, ADR-0015): launch's look at the remembered folder and
    /// then the ordinary open, `vault://opened` included. It never switches: once any vault
    /// has been announced since the process started it answers `None` and changes nothing,
    /// as it does when the folder is left again and once the window is closing. Not for the
    /// webview's thread.
    ///
    /// # Errors
    ///
    /// As [`AppState::choose_vault_with`], but for `VaultNotFound`, which is `Ok(None)`.
    pub fn open_last_vault(&self) -> Result<Option<VaultOpened>, IpcError> {
        // Before `opening`: the look and the asking can hang, and closing the window
        // waits for that lock.
        let Remembered::Opens(path) = self.look_at_remembered() else {
            return Ok(None);
        };
        let asked = match self.ask_folder(OpenVaultArgs {
            root: path.display().to_string(),
        }) {
            Ok(asked) => asked,
            Err(IpcError::VaultNotFound { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let opening = self.lock_opening();
        if self.window_closing() || self.vaults_opened.load(Ordering::Relaxed) != 0 {
            return Ok(None);
        }
        self.open_vault_guarded(&opening, asked, SeratIndexOpen::default(), false)
            .map(Some)
    }

    /// `choose_vault`, with the folder dialog supplied as `pick` (task #151, US-01). The
    /// webview never sends a path: `pick` is the native dialog, run on the calling thread,
    /// which must not be the webview's. A cancelled dialog is `Ok(None)` and changes
    /// nothing; a chosen folder goes through the same switch as any open: the folder is
    /// asked first, with no lock held (task #468), then the current vault is flushed and
    /// closed and the new one spawned, under `opening`.
    ///
    /// # Errors
    ///
    /// As [`AppState::open_vault`].
    pub fn choose_vault_with(
        &self,
        pick: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<Option<VaultOpened>, IpcError> {
        let Some(root) = pick() else {
            return Ok(None);
        };
        let asked = self.ask_folder(OpenVaultArgs {
            root: root.display().to_string(),
        });
        // After the pick and the asking, under `opening`: either can outlive the window's
        // close, and a vault opened once the exit's close has run is never closed cleanly.
        // Such a pick is a cancel.
        let opening = self.lock_opening();
        if self.window_closing() {
            return Ok(None);
        }
        self.open_vault_guarded(&opening, asked?, SeratIndexOpen::default(), false)
            .map(Some)
    }

    /// What is left of [`CLOSE_LIMIT`]. The first call starts it: the close request, or
    /// the exit or the drop that no request came before.
    pub(crate) fn close_time_left(&self) -> std::time::Duration {
        let limit = CLOSE_LIMIT;
        #[cfg(test)]
        let limit = self.hooks.close_limit.unwrap_or(limit);
        let now = std::time::Instant::now();
        let by = *self
            .close_by
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert(now + limit);
        by.saturating_duration_since(now)
    }

    /// The window's close or the process exit has closed the vault, under `opening`
    /// (task #151 review): from here a chosen folder is not opened.
    pub(crate) fn mark_closed_for_exit(&self) {
        self.closed_for_exit.store(true, Ordering::SeqCst);
        self.launch.wake();
    }

    /// Whether the window's close or the process exit has got as far as the vault. Asked
    /// under `opening` by every open before it installs anything.
    fn window_closing(&self) -> bool {
        self.closed_for_exit.load(Ordering::SeqCst) || self.window_destroyed.load(Ordering::SeqCst)
    }

    /// The canonical root of the open vault, if one is open.
    #[must_use]
    pub fn vault_root(&self) -> Option<PathBuf> {
        self.open_lock()
            .as_ref()
            .map(|open| open.vault.root().to_path_buf())
    }

    /// The open vault's checkpointer facts, for the `--bench-save-list` run to tag its
    /// samples with (task #196, NFR-PRF-03). Read-only atomics; `None` with no vault or
    /// before the index handle exists.
    #[must_use]
    pub fn wal_health(&self) -> Option<Arc<serat_index::WalHealth>> {
        self.open_lock()
            .as_ref()
            .and_then(|open| open.publisher.wal_health())
    }

    /// Wait until every save submitted so far has been committed, for the
    /// `--bench-save-list` run (task #196): a writer barrier (`flush`), which is
    /// answered after the queue ahead of it. `false` when there is no handle, or the
    /// writer is gone. Never on a product path.
    pub fn flush_index_for_bench(&self) -> bool {
        use serat_core::IndexWriter as _;
        let Some(open) = self
            .open_lock()
            .as_ref()
            .map(|o| Arc::clone(&o.index_handle))
        else {
            return false;
        };
        let writer = {
            let guard = open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                Some(handle) => handle.writer(),
                None => return false,
            }
        };
        writer.flush().is_ok()
    }

    // -- internals ----------------------------------------------------------

    /// Rule 2, applied before any filesystem call.
    pub(crate) fn vault_path(raw: &str) -> Result<VaultPath, IpcError> {
        VaultPath::new(raw).map_err(from_vault_error)
    }

    /// The open vault, or the boundary's way of saying there isn't one.
    fn vault(&self) -> Result<Arc<Vault>, IpcError> {
        self.open_lock()
            .as_ref()
            .map(|open| Arc::clone(&open.vault))
            .ok_or_else(|| IpcError::VaultNotFound {
                path: String::new(),
            })
    }

    /// Resolve a vault-relative path against the open vault. Exposed for the doc table
    /// above and used by tests; the commands go through [`AppState::vault_path`].
    ///
    /// # Errors
    ///
    /// As [`AppState::vault_path`], plus [`IpcError::VaultNotFound`] with no vault open.
    pub fn resolve(&self, raw: &str) -> Result<PathBuf, IpcError> {
        let path = Self::vault_path(raw)?;
        self.vault()?.resolve(&path).map_err(from_vault_error)
    }

    /// §3.1.1's save path, steps 2-4, composed at the one call site that needs them
    /// ([`AppState::write_file`]).
    ///
    /// No barrier: `IndexHandle::apply` submits and returns, and this never calls
    /// `writer().flush()` -- doing so here is exactly what §2.2 forbids on the save
    /// path (design goal 2). `apply_and_wait` does not exist in `serat-index` for the
    /// same reason; composing the two primitives at the call site is what keeps a
    /// barrier visible where one is used, and there is deliberately no barrier at this
    /// one.
    ///
    /// A no-op, not an error, in two cases that architecture already accounts for:
    /// the index actor has not yet produced a handle (`IndexHandleSlot`'s doc comment
    /// -- `open_vault` returns before the open check finishes, or the opener never
    /// produced one at all), or the writer refuses under backpressure
    /// (`IndexHandle::apply`'s own doc comment). Both degrade to the watcher's slower
    /// path rather than failing the save (design goal 5) -- the watcher was never told
    /// to suppress this write's echo, since nothing here recorded one, so its own
    /// event for this file indexes it a moment later. F-382: those two cases (and a
    /// third, an open that failed outright) are indistinguishable from each other and
    /// from success at the call site -- `write_file` returns `Ok` in all of them -- so
    /// each branch below counts itself into [`AppState::save_path_outcomes`] rather
    /// than only being distinguishable by reading this function.
    ///
    /// **Echo ordering.** This function does not decide when a write is recorded for
    /// echo suppression -- it decides only whether `apply` is called at all. Ordering
    /// is entirely `apply_via`'s (`serat-index/src/incremental.rs`): the echo hash is
    /// recorded only once `writer.submit(op)` has returned `Ok` (F-224/F-226), never
    /// before and never on a path this function takes if the submit failed. Calling
    /// the same, unmodified `IndexHandle::apply` rather than reimplementing any part
    /// of it is what makes that guarantee travel here unchanged: there is no second
    /// place that could get the ordering wrong.
    ///
    /// **The slot lock is not held across the read and the parse (F-382, ADR-0020
    /// decision 2).** The index handle lives behind the slot's mutex because dropping it
    /// stops the writer, so something has to own it. This function clones a
    /// [`serat_index::WriterHandle`] (cheap, `Clone`) out of the slot under the lock,
    /// releases the lock, and only then calls [`serat_index::apply`] with the clone: the
    /// stat, read, hash and parse of the note, the submit and the echo record all run
    /// without it. A second save on another note, and the watcher consumer's
    /// `reconciler()` (which takes the same mutex), no longer wait behind a parse.
    /// F-382's earlier text called that seam unreachable; `IndexHandle::writer()` and
    /// the public `serat_index::apply` made it reachable, and this is the use.
    ///
    /// A clone can outlive its writer. If a `rebuild_index` (or a close) stopped the
    /// writer between the clone and the submit, the submit answers `WriterStopped`: the
    /// save is counted as refused, no echo is recorded, and its watcher event indexes it
    /// (the degraded path above, design goal 5). The opposite case is harmless: a clone
    /// whose writer accepted the submit just before `rebuild_in_place` stopped it commits
    /// into an `index.db` that is about to be deleted, and records an echo, but the save's
    /// rename preceded the submit and the rebuild re-walks the disk after the writer has
    /// stopped, so it reads the saved bytes. The save's open-vault lock is still held
    /// shared by the caller, so the close guarantee (the submit precedes the clean-close
    /// marker) is unchanged.
    ///
    /// **Nothing is announced here (ADR-0020 decision 3).** `index://changed` is
    /// emitted by the writer's commit observer after the batch commits, so a view that
    /// re-reads on the event sees the save. Calling `notifier().changed()` at the submit
    /// would announce a state the reader cannot see yet.
    fn submit_to_index(&self, open: &OpenVault, path: &VaultPath) {
        // Task #207: one load of the arm flag serves the whole function (report-only).
        let armed = serat_vault::save_phases::armed();
        if armed {
            // The write's return and the bookkeeping before here are not the load's.
            serat_vault::save_phases::mark(serat_vault::save_phases::SavePhase::Other);
        }
        // A save is writer activity: the background index check waits for quiet (task #69).
        open.indexer.activity().touch();
        let vault = &*open.vault;
        let writer = {
            let guard = open
                .index_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(handle) = guard.as_ref() else {
                self.save_handle_missing.fetch_add(1, Ordering::Relaxed);
                return;
            };
            handle.writer()
        };
        if armed {
            // The slot's lock wait is not the load's either.
            serat_vault::save_phases::mark(serat_vault::save_phases::SavePhase::Other);
        }
        // Tests hold a save inside its load, which is where the lock used to be held.
        #[cfg(test)]
        let hooked = self
            .hooks
            .in_save_load
            .clone()
            .map(|hook| LoadHook { vault, hook });
        #[cfg(test)]
        let source: &dyn serat_core::NoteSource = match &hooked {
            Some(hooked) => hooked,
            None => vault,
        };
        #[cfg(not(test))]
        let source: &dyn serat_core::NoteSource = vault;
        let parser = CommonMarkParser::new();
        // The `Err` case is deliberately not propagated to `write_file`'s caller,
        // for the same reason there is no barrier: the command's contract answers
        // for the vault write, not for whether the index heard about it, and a
        // write that reached disk must never be reported as failed because the
        // index writer was busy. It is still counted (F-382), which is the
        // difference between "swallowed" and "unobserved".
        // `--bench-save-list` arms the per-phase timing (task #207, report-only); the product
        // path reads one relaxed flag here and takes the first arm unchanged.
        let applied = if armed {
            serat_index::apply(
                &TimedWriter(&writer),
                source,
                &TimedParser(&parser),
                vault,
                path,
            )
        } else {
            serat_index::apply(&writer, source, &parser, vault, path)
        };
        match applied {
            Ok(()) => {
                self.save_submitted.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                self.save_writer_refused.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn not_open() -> IpcError {
        IpcError::VaultNotFound {
            path: String::new(),
        }
    }

    /// Rebuild the open vault's index while it stays open (`rebuild_in_place`): the user
    /// asked for it, or an owner of the index found it unusable. Not a command -- the
    /// contract names `RebuildReason::UserRequested` and no command to ask for it yet.
    ///
    /// **Readers.** `rebuild_in_place` deletes `index.db`, which on Windows fails while
    /// any connection holds it. The search slot is suspended and closed here; every
    /// other reader (the switcher's build, the reconciler's rounds) holds a lease that
    /// `rebuild_in_place` waits for, up to 10 s (task #389). If one outlasts that, or
    /// another program holds the file, the old index is put back and `Ready` published
    /// again.
    ///
    /// Publishes `Rebuilding`, then `Ready` (or `Unavailable`). Runs on the caller's
    /// thread, which must not be the webview's. The search connection is suspended first
    /// (`rebuild_in_place`'s `release`, and the slot must not reopen the file before it
    /// is deleted), the handle epoch is bumped for the new handle, and anything the
    /// consumer received meanwhile is kept and indexed afterwards. Saves in the window
    /// find no handle and degrade to the watcher path, as during an open-time rebuild
    /// (F-450).
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] with no vault open; [`IpcError::Io`] if there is no
    /// index handle to rebuild (the open check has not produced one, or failed), or if
    /// the rebuild failed: the index is then still there and `Ready` when the file was
    /// in use, and `Unavailable` otherwise, until [`AppState::retry_index`].
    pub fn rebuild_index(&self) -> Result<(), IpcError> {
        // TODO(S7, task #96): this runs `rebuild_in_place` on the caller's thread, outside
        // the index actor and `ActorCell`. An opening of the same vault waits for it
        // (`Rebuild`, #423). Before it is wired to a command it must run off that thread.
        // An exit waits neither for this nor for the background check's rebuild
        // (`rebuild_open_index`), which is the one that runs today.
        rebuild_open_index(
            &self.rebuild_parts()?,
            crate::ipc::RebuildReason::UserRequested,
            None,
        )
    }

    /// `retry_index`: try an unavailable index again inside the open vault (task #394;
    /// architecture §3.4, *Trying an unavailable index again*; FR-VLT-04, NFR-REL-01).
    /// The vault, its id and the editor are left alone. Returns once the new actor is
    /// started; how the try ends comes on `index://status`. Does nothing unless the
    /// state is `Unavailable`. Waits for `opening`: not for the webview's thread.
    ///
    /// # Errors
    ///
    /// [`IpcError::VaultNotFound`] if `vault_id` is not the open vault's.
    pub fn retry_index(&self, args: &RetryIndexArgs) -> Result<(), IpcError> {
        self.retry_index_with(args, SeratIndexOpen::default())
    }

    /// [`AppState::retry_index`] with the open check injected.
    pub(crate) fn retry_index_with<O: IndexOpen>(
        &self,
        args: &RetryIndexArgs,
        mut opener: O,
    ) -> Result<(), IpcError> {
        let _opening = self.lock_opening();
        // Cloned out, so that the open-vault lock is not held while anything is published.
        let (vault, publisher, cell, slot, search, indexer, extraction, watch) = {
            let guard = self.open_lock();
            let open = guard
                .as_ref()
                .filter(|open| open.publisher.vault_id() == args.vault_id)
                .ok_or_else(Self::not_open)?;
            (
                Arc::clone(&open.vault),
                Arc::clone(&open.publisher),
                Arc::clone(&open.index),
                Arc::clone(&open.index_handle),
                Arc::clone(&open.search),
                Arc::clone(&open.indexer),
                Arc::clone(&open.extraction),
                open.walk.rewatch(),
            )
        };
        if !matches!(publisher.status().state, IndexState::Unavailable { .. }) {
            return Ok(());
        }
        // The old actor published that as its last work, so this does not wait. Were it
        // still there past the deadline, the index lock would keep the new one out.
        let old = cell.lock().actor.take();
        if let Some(mut actor) = old {
            actor.join_or_register(self.actor_deadline, vault.identity(), &self.detached);
        }
        // A search that began before the failure may have left its connection here.
        search.close();
        // A rebuild that failed at run time left the queue paused.
        extraction.resume();
        watch.ask();
        // Whatever changed while there was no index is found by comparing everything.
        // #423: a press is somebody asking, so everything starts afresh.
        indexer.reset_health();
        indexer.owe_rescan();
        publisher.publish(IndexState::Opening { reason: None });
        // After `Opening`: this sends the status again, and it described the old index.
        publisher.set_check_problems(None);
        // A rebuild commits in bulk and announces nothing.
        let notifier = Arc::downgrade(indexer.notifier());
        publisher.once_ready(move || {
            if let Some(notifier) = notifier.upgrade() {
                notifier.changed();
            }
        });
        opener.install_commit_observer(indexer.notifier().commit_observer());
        opener.expect_folder(vault.identity());
        let root = vault.root().to_path_buf();
        let index_dir = index_dir_for(&root);
        let installed = cell.install(|| {
            IndexActor::spawn_into(
                slot,
                Arc::clone(&publisher),
                opener,
                root,
                index_dir.clone(),
                Arc::clone(&search.epoch),
            )
        });
        if let Err(err) = installed {
            publisher.publish(IndexState::Unavailable {
                message: format!("could not start the index thread: {err}"),
                path: index_dir.display().to_string(),
            });
        }
        Ok(())
    }

    fn rebuild_parts(&self) -> Result<RebuildParts, IpcError> {
        let guard = self.open_lock();
        let open = guard.as_ref().ok_or_else(Self::not_open)?;
        Ok(RebuildParts {
            vault: Arc::clone(&open.vault),
            publisher: Arc::clone(&open.publisher),
            slot: Arc::clone(&open.index_handle),
            search: Arc::clone(&open.search),
            indexer: Arc::clone(&open.indexer),
            checks: Arc::clone(&open.checks),
            extraction: Arc::clone(&open.extraction),
            detached: Arc::clone(&self.detached),
            #[cfg(test)]
            hooks: RebuildHooks::default(),
        })
    }

    /// Read again, now, the files given up on for another process's lease `age` or
    /// longer ago (task #388). The consumer's tick does this by itself after a while.
    pub fn retry_leased_files(&self, age: std::time::Duration) {
        let indexer = self
            .open_lock()
            .as_ref()
            .map(|open| Arc::clone(&open.indexer));
        if let Some(indexer) = indexer {
            indexer.retry_leased(age);
        }
    }

    /// Close the open vault, if any: the consumer stops, the index is closed cleanly
    /// (`IndexHandle::close`: queued work applied, WAL checkpointed, clean-close marker
    /// set) and later commands answer `VaultNotFound`. Idempotent.
    ///
    /// Called when another vault is opened, and at exit. Without it every session reads
    /// as unclean at the next open and pays an mtime comparison per file.
    ///
    /// **Ordering.** The open-vault lock is taken exclusively, which waits for every
    /// `write_file`/`save_patch` that holds it shared (each holds it across its write
    /// and its submit), so the last save is submitted before the close. The close itself
    /// runs after the lock is released, on the caller's thread: the application calls
    /// this from a thread of its own, never the webview's, and before the window is
    /// destroyed.
    pub fn close_vault(&self) {
        self.close_vault_now();
    }

    /// The id of the open vault, if any.
    #[must_use]
    pub fn vault_id(&self) -> Option<String> {
        self.open_lock()
            .as_ref()
            .map(|open| open.publisher.status().vault_id)
    }

    /// `flush_ack`: the editor's answer to `app://closing`. Ends the wait in progress.
    /// An ack for another vault or another attempt, a second one for the same attempt,
    /// or one with no wait in progress, is ignored.
    pub fn flush_ack(&self, args: &FlushAckArgs) {
        let mut state = self
            .flush
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(wait) = state.wait.as_mut()
            && wait.vault_id == args.vault_id
            && wait.attempt == args.attempt
            && wait.ack.is_none()
        {
            wait.ack = Some(args.saved);
            self.flush_cv.notify_all();
        }
    }

    /// Give the editor a bounded chance to flush, then close the vault whatever came of
    /// it (NFR-REL-01). For the window's close: a page that hangs must never keep the
    /// application open. A vault switch uses [`AppState::close_for_switch`].
    ///
    /// Callers hold `opening` (proved by the guard argument; lock order: `opening`, then
    /// the close wait), so a window close and a vault switch are serialised: the later
    /// one finds the vault already closed and does nothing.
    pub(crate) fn close_after_flush(
        &self,
        opening: &std::sync::MutexGuard<'_, ()>,
        deadline: std::time::Duration,
    ) -> FlushOutcome {
        let flush = self.flush_editor(opening, deadline);
        if flush.outcome == FlushOutcome::TimedOut {
            eprintln!(
                "serat: the editor did not acknowledge the flush within {deadline:?}; \
                 closing the vault anyway"
            );
        }
        self.close_vault_now();
        flush.outcome
    }

    /// The same flush, for a vault switch: the vault is closed only if nothing typed is
    /// unsaved (architecture §3.1.1 item 6, task #390; NFR-REL-01, FR-EDT-01).
    /// Otherwise it stays open and untouched, and `app://closing-cancelled` is emitted
    /// if `app://closing` was. It takes the open-vault lock only shared before that
    /// answer, because a save that hangs may hold it.
    fn close_for_switch(
        &self,
        opening: &std::sync::MutexGuard<'_, ()>,
        deadline: std::time::Duration,
    ) -> Result<(), IpcError> {
        let flush = self.flush_editor(opening, deadline);
        if flush.saved {
            self.close_vault_now();
            return Ok(());
        }
        if let Some(closing) = flush.asked {
            self.events.emit_closing_cancelled(&ClosingCancelled {
                vault_id: closing.vault_id,
                attempt: closing.attempt,
            });
        }
        Err(IpcError::VaultNotClosed)
    }

    /// Ask the editor to flush and wait for its answer or `deadline`. With no vault open
    /// there is nothing to ask; with one it is always asked, whatever is registered as
    /// open, because the editor can hold a buffer that never was (`note_opened` refuses a
    /// stale base; tasks #390 and #391). `save_patch` and `write_file` are accepted
    /// throughout,
    /// because the vault stays open. Blocks the caller: run it on a thread of its own,
    /// never the webview's.
    fn flush_editor(
        &self,
        _opening: &std::sync::MutexGuard<'_, ()>,
        deadline: std::time::Duration,
    ) -> Flush {
        // The guard clears the wait however this ends.
        let _guard = CloseGuard(self);
        let open_vault = self
            .open_lock()
            .as_ref()
            .map(|open| open.publisher.status().vault_id);
        let Some(vault_id) = open_vault else {
            return Flush {
                outcome: FlushOutcome::Immediate,
                asked: None,
                saved: true,
            };
        };
        let attempt = self.closing_attempts.fetch_add(1, Ordering::Relaxed) + 1;
        self.flush
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .wait = Some(FlushWait {
            vault_id: vault_id.clone(),
            attempt,
            ack: None,
        });
        // Outside the lock; a panicking sink is treated as not emitted.
        let event = AppClosing {
            vault_id,
            deadline_ms: u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX),
            attempt,
        };
        let announced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.events.emit_closing(&event)
        }))
        .unwrap_or(false);
        if !announced {
            return Flush {
                outcome: FlushOutcome::Immediate,
                asked: None,
                saved: false,
            };
        }
        let ack = self.wait_for_ack(deadline);
        Flush {
            outcome: match ack {
                Some(_) => FlushOutcome::Acked,
                None => FlushOutcome::TimedOut,
            },
            asked: Some(event),
            saved: ack == Some(true),
        }
    }

    /// The `saved` of the ack, or `None` if the deadline passed first.
    fn wait_for_ack(&self, deadline: std::time::Duration) -> Option<bool> {
        let state = self
            .flush
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (state, _) = self
            .flush_cv
            .wait_timeout_while(state, deadline, |s| {
                s.wait.as_ref().is_some_and(|w| w.ack.is_none())
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.wait.as_ref().and_then(|w| w.ack)
    }

    /// The open/switch lock. Lock order (architecture §3.1.1 item 6): this is taken
    /// before the close-wait lock, never the reverse; the window-close thread takes it
    /// too, which serialises a close against a vault switch.
    pub(crate) fn lock_opening(&self) -> std::sync::MutexGuard<'_, ()> {
        self.opening
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Destroy the window once: the first caller to claim it gets `true`.
    pub(crate) fn claim_window_destroy(&self) -> bool {
        let first = !self.window_destroyed.swap(true, Ordering::SeqCst);
        self.launch.wake();
        first
    }

    fn close_vault_now(&self) {
        let open = self.open_lock_mut().take();
        if let Some(open) = open {
            self.startup.set_vault(None);
            open.shut_down(&self.detached);
        }
    }

    /// A snapshot of how many `write_file` calls have taken each branch of the save
    /// path so far (F-382). Diff two snapshots around a benchmark run rather than
    /// reading this mid-write: it answers "how many, of what kind, since the process
    /// started", not "what just happened".
    #[must_use]
    pub fn save_path_outcomes(&self) -> SavePathOutcomes {
        SavePathOutcomes {
            handle_missing: self.save_handle_missing.load(Ordering::Relaxed),
            writer_refused: self.save_writer_refused.load(Ordering::Relaxed),
            submitted: self.save_submitted.load(Ordering::Relaxed),
        }
    }

    /// Close the open vault's index and leave the published state alone, so that a test
    /// can delete `index.db` behind a `Ready`. Windows refuses to delete a file SQLite
    /// still holds.
    #[cfg(test)]
    pub(crate) fn release_index(&self) {
        let guard = self.open_lock();
        let open = guard.as_ref().expect("open");
        open.extraction.pause();
        let handle = open.index_handle.lock().expect("slot").take();
        handle.expect("a handle").close().expect("close");
    }

    fn open_lock(&self) -> std::sync::RwLockReadGuard<'_, Option<OpenVault>> {
        self.open
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn open_lock_mut(&self) -> std::sync::RwLockWriteGuard<'_, Option<OpenVault>> {
        self.open
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// serat-index's cause in the contract's terms.
fn behind_cause(cause: serat_core::IndexCause) -> crate::ipc::BehindCause {
    use crate::ipc::BehindCause;
    use serat_core::IndexCause as Core;
    match cause {
        Core::Locked => BehindCause::Locked,
        Core::DiskFull => BehindCause::DiskFull,
        Core::ReadOnly => BehindCause::ReadOnly,
        Core::Other => BehindCause::Other,
    }
}

/// Everything a rebuild of the open vault's index needs, so it can run from a thread that
/// holds no `AppState` (task #69).
#[derive(Clone)]
struct RebuildParts {
    vault: Arc<Vault>,
    publisher: Arc<Publisher>,
    slot: IndexHandleSlot,
    search: Arc<crate::reads::SearchSlot>,
    indexer: Arc<Indexer>,
    checks: Arc<crate::quick_check::QuickCheckRunner>,
    extraction: Arc<Extraction>,
    /// Where a rebuild says it has the index, for an opening of the same vault.
    detached: Arc<DetachedWriters>,
    #[cfg(test)]
    hooks: RebuildHooks,
}

/// A rebuild's flag in [`DetachedWriters`] (#423): the rebuild runs outside the index
/// actor, and a close registers nothing for it. Fired when dropped, so on every way out
/// and on a panic.
struct Rebuild(Arc<std::sync::atomic::AtomicBool>);

impl Rebuild {
    fn register(detached: &DetachedWriters, vault: &Vault) -> Self {
        let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
        detached.register(vault.identity(), Arc::clone(&ended));
        Self(ended)
    }
}

impl Drop for Rebuild {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Put a rebuild's handle back, then see whether the vault closed meanwhile, and close it
/// if so: in the other order a close between the two leaves a handle in a slot nobody
/// looks at. `false` when the vault is closed.
fn put_back(parts: &RebuildParts, handle: serat_index::IndexHandle) -> bool {
    let slot = || {
        parts
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    *slot() = Some(handle);
    #[cfg(test)]
    if let Some(hook) = &parts.hooks.ending {
        hook();
    }
    if !parts.publisher.is_retired() {
        return true;
    }
    // Empty if the close came after the handle was back: then it has closed it.
    let left = slot().take();
    if let Some(Err(err)) = left.map(serat_index::IndexHandle::close) {
        eprintln!("serat: the index did not close cleanly: {err}");
    }
    false
}

/// Where a test holds a rebuild.
#[cfg(test)]
#[derive(Clone, Default)]
struct RebuildHooks {
    /// The handle is out of the slot, and nothing is removed yet.
    taken: Option<Arc<dyn Fn() + Send + Sync>>,
    /// In the middle of putting the handle back.
    ending: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Before each file the rebuild reads.
    loading: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The rebuild's source, with [`RebuildHooks::loading`] in front of each read.
#[cfg(test)]
pub(crate) struct Hooked<'a>(
    pub(crate) &'a dyn serat_core::NoteSource,
    pub(crate) Option<Arc<dyn Fn() + Send + Sync>>,
);

#[cfg(test)]
impl serat_core::NoteSource for Hooked<'_> {
    fn entries(&self) -> Result<Vec<serat_core::SourceEntry>, serat_core::VaultError> {
        self.0.entries()
    }

    fn load(
        &self,
        path: &serat_core::VaultPath,
    ) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
        if let Some(hook) = &self.1 {
            hook();
        }
        self.0.load(path)
    }
}

/// `AppState::rebuild_index`'s work, for `reason`. Holds the check runner's guard for its whole
/// duration, so it waits for a background index check that is running and none starts under it.
///
/// `damaged`: the status of the writer whose index was found damaged. Where the slot holds
/// another writer by now, that index has been dealt with, and nothing is done.
fn rebuild_open_index(
    parts: &RebuildParts,
    reason: crate::ipc::RebuildReason,
    damaged: Option<&Arc<serat_index::WriterStatus>>,
) -> Result<(), IpcError> {
    let _exclusive = parts.checks.exclusive();
    let (vault, publisher, slot, search, indexer) = (
        &parts.vault,
        &parts.publisher,
        &parts.slot,
        &parts.search,
        &parts.indexer,
    );
    let index_dir = index_dir_for(vault.root());
    // Asked under the guard: another rebuild for the same damage has let go of it.
    let replaced = damaged.is_some_and(|met| {
        slot.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|handle| !Arc::ptr_eq(&handle.writer_status(), met))
    });
    if replaced {
        return Ok(());
    }
    // Before the handle is taken, and before it (and so dropped after): from here until
    // this returns, an opening of this vault waits.
    let _registered = Rebuild::register(&parts.detached, vault);
    let mut handle = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .ok_or_else(|| IpcError::Io {
            path: index_dir.display().to_string(),
            message: "there is no open index to rebuild".to_owned(),
        })?;
    // Closed just now: nobody to rebuild for, and the next opening is waiting.
    if publisher.is_retired() {
        // Exit retires before it stops the queue: the queue goes before its writer does.
        parts.extraction.pause();
        // A damaged index is not marked clean.
        if matches!(reason, crate::ipc::RebuildReason::Corrupt) {
            handle.distrust();
        }
        if let Err(err) = handle.close() {
            eprintln!("serat: the index did not close cleanly: {err}");
        }
        return Ok(());
    }
    #[cfg(test)]
    if let Some(hook) = &parts.hooks.taken {
        hook();
    }
    // The queue holds this writer and reads this database: stopped before either goes.
    parts.extraction.pause();
    publisher.publish(IndexState::Rebuilding {
        reason,
        done: 0,
        total: 0,
        walk_complete: false,
    });
    search.suspend();
    let parser = CommonMarkParser::new();
    let source = vault.bulk();
    #[cfg(test)]
    let source = Hooked(&source, parts.hooks.loading.clone());
    let rebuilt = handle.rebuild_in_place(
        &|| search.close(),
        &source,
        &parser,
        vault.root(),
        // A held batch ends the wait when the vault closes (#423).
        &|| publisher.is_retired(),
    );
    match rebuilt {
        Ok((handle, _report)) => {
            let note_count = handle.note_count().unwrap_or(0);
            if !put_back(parts, handle) {
                return Ok(());
            }
            search.epoch.fetch_add(1, Ordering::SeqCst);
            search.resume();
            indexer.index_rebuilt();
            // `Ready` after `Rebuilding` starts a new queue.
            parts.extraction.resume();
            publisher.publish(IndexState::Ready { note_count });
            indexer.notifier().changed();
            Ok(())
        }
        Err(serat_index::RebuildFailed {
            error,
            kept: Some(mut handle),
        }) => {
            // A reader outlasted the wait, or another program holds the file: nothing
            // was removed, the old index serves on, and the caller is told (#389).
            // First: a vault that closed during the wait must not mark it clean either.
            if matches!(reason, crate::ipc::RebuildReason::Corrupt) {
                // The check's problems stay on the status, and the next open checks
                // again.
                handle.distrust();
            }
            let note_count = handle.note_count().unwrap_or(0);
            if !put_back(parts, *handle) {
                return Ok(());
            }
            // The writer may be a new one, over the old file.
            search.epoch.fetch_add(1, Ordering::SeqCst);
            search.resume();
            parts.extraction.resume();
            // A reconciliation round that met the removal gave up part way.
            indexer.owe_rescan_after_rebuild();
            if matches!(reason, crate::ipc::RebuildReason::Corrupt) {
                indexer.damage_kept();
            }
            publisher.publish(IndexState::Ready { note_count });
            indexer.notifier().changed();
            Err(IpcError::Io {
                path: index_dir.display().to_string(),
                message: error.to_string(),
            })
        }
        Err(serat_index::RebuildFailed { error: err, .. }) => {
            // No handle is left (rebuild_in_place's contract): the index is
            // unavailable until the user asks for another try, and the vault stays editable.
            search.resume();
            // No queue will run again, so nothing is said of extraction.
            publisher.clear_extraction();
            publisher.publish(IndexState::Unavailable {
                message: format!("the index could not be rebuilt: {err}"),
                path: index_dir.display().to_string(),
            });
            Err(IpcError::Io {
                path: index_dir.display().to_string(),
                message: err.to_string(),
            })
        }
    }
}

/// [`RebuildParts`] held weakly, for the background index check's long wait.
#[derive(Clone)]
struct WeakParts {
    vault: std::sync::Weak<Vault>,
    publisher: std::sync::Weak<Publisher>,
    slot: std::sync::Weak<Mutex<Option<serat_index::IndexHandle>>>,
    search: std::sync::Weak<crate::reads::SearchSlot>,
    indexer: std::sync::Weak<Indexer>,
    extraction: std::sync::Weak<Extraction>,
    detached: Arc<DetachedWriters>,
}

impl WeakParts {
    /// The parts, if the vault is still alive and not closing.
    fn live(&self, checks: &Arc<crate::quick_check::QuickCheckRunner>) -> Option<RebuildParts> {
        let parts = RebuildParts {
            vault: self.vault.upgrade()?,
            publisher: self.publisher.upgrade()?,
            slot: self.slot.upgrade()?,
            search: self.search.upgrade()?,
            indexer: self.indexer.upgrade()?,
            extraction: self.extraction.upgrade()?,
            checks: Arc::clone(checks),
            detached: Arc::clone(&self.detached),
            #[cfg(test)]
            hooks: RebuildHooks::default(),
        };
        (!parts.indexer.stopped() && !parts.publisher.is_retired()).then_some(parts)
    }
}

/// The background index check of an unclean open (task #69; see [`crate::quick_check`]): wait
/// for the writer to be idle, run `PRAGMA quick_check` once, and on damage say so on the status
/// and rebuild. Runs on its own thread.
fn background_index_check(
    weak: &WeakParts,
    checks: &Arc<crate::quick_check::QuickCheckRunner>,
    timing: (std::time::Duration, std::time::Duration),
    checked: Option<&(dyn Fn() + Send + Sync)>,
) {
    let (idle, spacing) = timing;
    let Some(index_dir) = weak
        .vault
        .upgrade()
        .map(|vault| index_dir_for(vault.root()))
    else {
        return;
    };
    let poll = crate::quick_check::POLL
        .min(idle / 4)
        .max(std::time::Duration::from_millis(5));
    // The writer of the index the check looks at.
    let looked_at = std::cell::RefCell::new(None);
    let ran = checks.run_when_idle(
        idle,
        spacing,
        poll,
        &|| weak.live(checks).is_none(),
        &|| {
            weak.live(checks).is_some_and(|parts| {
                matches!(parts.publisher.status().state, IndexState::Ready { .. })
                    && parts
                        .slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .is_some()
            })
        },
        &|| {
            *looked_at.borrow_mut() = weak.live(checks).and_then(|parts| {
                let slot = parts
                    .slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                slot.as_ref().map(serat_index::IndexHandle::writer_status)
            });
            serat_index::quick_check(&index_dir)
        },
    );
    if let Some(hook) = checked {
        hook();
    }
    match ran {
        crate::quick_check::Ran::Checked(Ok(serat_index::QuickCheck::Problems(found))) => {
            eprintln!(
                "serat: the index check found {} problem(s) ({}); rebuilding",
                found.len(),
                found.first().map_or("", String::as_str)
            );
            let Some(parts) = weak.live(checks) else {
                return;
            };
            parts
                .publisher
                .set_check_problems(Some(u32::try_from(found.len()).unwrap_or(u32::MAX)));
            // The fact stays while the rebuild runs, and goes with it.
            let looked_at = looked_at.into_inner();
            let reason = crate::ipc::RebuildReason::Corrupt;
            let rebuilt = rebuild_open_index(&parts, reason, looked_at.as_ref());
            // Also where another had rebuilt it first, unless that one kept the index.
            if rebuilt.is_ok() && !parts.indexer.damage_stands() {
                parts.publisher.set_check_problems(None);
            }
        }
        crate::quick_check::Ran::Checked(Ok(serat_index::QuickCheck::Clean)) => {}
        crate::quick_check::Ran::Checked(Err(err)) => {
            eprintln!("serat: the background index check could not run: {err}");
        }
        crate::quick_check::Ran::Skipped(_) => {}
    }
}

mod launch;
pub use launch::{LAUNCH_WAIT, LaunchOpen};
#[cfg(test)]
mod close_tests;
#[cfg(test)]
mod launch_tests;
#[cfg(test)]
mod switch_flush_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{RebuildReason, SwitcherCorpus};
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn fixture(name: &str) -> crate::TestDir {
        let dir =
            crate::test_temp_dir().join(format!("serat-app-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("10-projects")).expect("fixture");
        std::fs::write(
            dir.join("10-projects/serat.md"),
            "---\ntype: project\n---\n\n# Serat\n",
        )
        .expect("fixture");
        std::fs::write(dir.join("contract.pdf"), [0x25, 0x50, 0x44, 0x46]).expect("fixture");
        std::fs::write(dir.join("broken.md"), [0xff, 0xfe, 0x00, 0x9f]).expect("fixture");
        crate::TestDir::new(dir)
    }

    fn state(dir: &Path) -> AppState {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        state
    }

    #[test]
    fn opening_a_vault_that_is_not_there_is_refused_by_name() {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let err = state
            .open_vault(OpenVaultArgs {
                root: crate::test_temp_dir()
                    .join("serat-no-such-vault")
                    .display()
                    .to_string(),
            })
            .expect_err("must not open");
        assert!(matches!(err, IpcError::VaultNotFound { .. }), "{err:?}");
    }

    /// TC-246, TC-247 (task #219): what a traced start records between the page's calls
    /// and Rust: `open_tree` arriving, the root listing's sending and source, and the
    /// page's points, from the accepted paint attempt and the first tree mark only.
    #[test]
    fn a_start_records_the_points_of_the_calls_that_counted() {
        let dir = fixture("split-points");
        let state = gateless(&dir);
        wait_ready(&state);
        let origin = |ms: f64| PaintPoints {
            time_origin_ms: Some(ms),
            ..PaintPoints::default()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("epoch")
            .as_secs_f64()
            * 1000.0;
        state
            .mark_first_paint(None, 10.0, 20.0, origin(now + 9e6))
            .expect_err("refused");
        state
            .mark_first_paint(Some(50.0), 10.0, 20.0, origin(now))
            .expect("accepted");
        state
            .mark_first_paint(Some(50.0), 10.0, 20.0, origin(now + 9e6))
            .expect("a repeat");

        // A tree mark refused before any stream is open leaves its points behind too.
        state.mark_tree(&MarkTreeArgs {
            mark: crate::ipc::TreeMark::FirstScreen,
            entries_in_model: 1,
            root_applied_ms: Some(9e6),
            sent_ms: Some(9e6),
        });
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        for root_applied in [100.0, 9e6] {
            state.mark_tree(&MarkTreeArgs {
                mark: crate::ipc::TreeMark::FirstScreen,
                entries_in_model: 1,
                root_applied_ms: Some(root_applied),
                sent_ms: Some(root_applied + 1.0),
            });
        }
        state.startup.mark_index_settled();
        state.startup.mark_buffer_rendered();
        wait_until("the trace", || state.startup.trace().is_ok());
        let trace = state.startup.trace().expect("trace");
        assert!(trace.t0_to_navigation_ms.expect("navigation") < 1e6);
        assert!(trace.t0_to_tree_asked_ms.expect("asked") > 0.0);
        assert!(trace.t0_to_root_sent_ms >= trace.t0_to_tree_asked_ms);
        assert!(trace.root_source.is_some());
        let applied = trace.t0_to_root_applied_ms.expect("applied");
        let navigation = trace.t0_to_navigation_ms.expect("navigation");
        assert!((applied - navigation - 100.0).abs() < 0.01);
        state.close_vault();
    }

    /// Task #219: the exit thread writes the trace as soon as a mark wakes it, so a
    /// mark's points have to be in the trace at that moment. Looked at from inside the
    /// mark, right after it has woken the waiters, so no thread has to win a race.
    #[test]
    fn the_points_are_in_the_trace_when_their_mark_wakes_the_waiters() {
        let dir = fixture("split-woken");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("epoch")
            .as_secs_f64()
            * 1000.0;
        for paint_last in [true, false] {
            let state = gateless(&dir);
            wait_ready(&state);
            let (send, log) = collecting_sender();
            state.open_tree(send).expect("open_tree");
            wait_until("WalkSettled", || settled(&log));
            state.startup.mark_index_settled();
            state
                .startup
                .mark_watcher(crate::startup::WatcherOutcome::Registered);
            state.startup.mark_buffer_rendered();

            // What the exit thread would have written, at each wake that completes it.
            let written = Arc::new(Mutex::new(Vec::new()));
            let writes = Arc::clone(&written);
            state.startup.on_woke(move |startup| {
                if let Ok(trace) = startup.trace() {
                    writes.lock().expect("traces").push(trace);
                }
            });
            let paint = || {
                let points = PaintPoints {
                    time_origin_ms: Some(now),
                    ..PaintPoints::default()
                };
                state
                    .mark_first_paint(Some(50.0), 10.0, 20.0, points)
                    .expect("accepted");
            };
            let tree = || {
                state.mark_tree(&MarkTreeArgs {
                    mark: crate::ipc::TreeMark::FirstScreen,
                    entries_in_model: 1,
                    root_applied_ms: Some(100.0),
                    sent_ms: Some(101.0),
                });
            };
            if paint_last {
                tree();
                paint();
            } else {
                paint();
                tree();
            }

            let written = written.lock().expect("traces");
            assert_eq!(written.len(), 1, "paint last: {paint_last}");
            let trace = &written[0];
            assert!(trace.t0_to_navigation_ms.is_some(), "{paint_last}");
            assert!(trace.t0_to_root_applied_ms.is_some(), "{paint_last}");
            assert!(trace.t0_to_tree_sent_ms.is_some(), "{paint_last}");
            state.close_vault();
        }
    }

    /// TC-247 (task #219): a tree asked for before the paint, on a ready index, is read
    /// from the index, and the trace says so.
    #[test]
    fn a_tree_opened_before_the_paint_on_a_ready_index_comes_from_the_index() {
        let dir = fixture("split-warm");
        let state = gateless(&dir);
        wait_ready(&state);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        state.startup.mark_index_settled();
        state
            .startup
            .mark_watcher(crate::startup::WatcherOutcome::Registered);
        state.startup.mark_buffer_rendered();
        state.mark_tree(&MarkTreeArgs {
            mark: crate::ipc::TreeMark::FirstScreen,
            entries_in_model: 1,
            root_applied_ms: None,
            sent_ms: None,
        });
        state
            .mark_first_paint(Some(50.0), 10.0, 20.0, PaintPoints::default())
            .expect("accepted");
        let trace = state.startup.trace().expect("complete");
        assert_eq!(trace.root_source, Some(crate::ipc::TreeSource::Index));
        assert!(trace.t0_to_root_sent_ms.is_some());
        state.close_vault();
    }

    #[test]
    fn mark_first_paint_forwards_the_real_argument_not_a_hardcoded_one() {
        // F-397 (task #113): the earlier `commands::mark_first_paint` reached into
        // `state.startup` and called `validate_paint_evidence` itself, which put the
        // forwarding logic nowhere a test could drive it — `tauri::State` has no
        // public constructor outside the framework — and a mutation that discarded
        // the caller's arguments and passed a hardcoded constant instead left every
        // existing test green. `AppState::mark_first_paint` is now that logic, and no
        // vault or running application is needed to exercise it. Each case below is
        // refused as the value actually sent — its own number legible in the
        // rejection — which a version substituting a hardcoded value could not
        // produce.
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let err = state
            .mark_first_paint(None, 10.0, 20.0, PaintPoints::default())
            .expect_err("None must be forwarded and refused, not replaced by a valid entry");
        assert!(
            err.reason.contains("no first-contentful-paint entry"),
            "{err:?}"
        );

        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let err = state
            .mark_first_paint(Some(50.0), 20.0, 10.0, PaintPoints::default())
            .expect_err("a non-increasing raf pair must be forwarded and refused");
        assert!(err.reason.contains("10.0"), "{err:?}");
        assert!(err.reason.contains("20.0"), "{err:?}");

        // The positive control: genuinely valid, internally consistent evidence is
        // still accepted, so the two rejections above are rejections of real values
        // crossing the call site, not a version of this method that refuses
        // everything.
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        assert!(
            state
                .mark_first_paint(Some(50.0), 10.0, 20.0, PaintPoints::default())
                .is_ok(),
            "genuinely valid, internally consistent evidence must still be accepted"
        );
    }

    #[test]
    fn a_rejected_paint_prints_its_reason_only_under_the_trace_env() {
        // Task #178, NFR-PRF-01, NFR-PRF-08, ADR-0014: a rejection was returned to the
        // page and never printed, so a rejected call and a dead page looked the same in
        // the job log. The sink is the seam; the trace path is what arms it.
        let lines = std::sync::Mutex::new(Vec::<String>::new());
        let sink = |line: &str| lines.lock().unwrap().push(line.to_owned());

        let traced = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot {
                trace: Some(std::path::PathBuf::from("trace.json")),
                ..Boot::default()
            },
            Settings::default(),
        );
        let err = traced
            .mark_first_paint_reporting(None, 10.0, 20.0, PaintPoints::default(), &sink)
            .expect_err("no paint entry is a rejection");
        let got = lines.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("serat: paint evidence rejected at "),
            "{got:?}"
        );
        assert!(got[0].ends_with(&err.reason), "{got:?}");

        // The frame gate's rejection is the other path through the same seam.
        traced
            .mark_first_paint_reporting(Some(50.0), 20.0, 10.0, PaintPoints::default(), &sink)
            .expect_err("a non-increasing pair is a rejection");
        assert_eq!(lines.lock().unwrap().len(), 2);

        // Accepted evidence prints nothing.
        traced
            .mark_first_paint_reporting(Some(50.0), 10.0, 20.0, PaintPoints::default(), &sink)
            .expect("valid");
        assert_eq!(lines.lock().unwrap().len(), 2);

        // No trace env: the rejection is still returned and nothing is printed.
        let user = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        user.mark_first_paint_reporting(None, 10.0, 20.0, PaintPoints::default(), &sink)
            .expect_err("still rejected");
        assert_eq!(
            lines.lock().unwrap().len(),
            2,
            "a user's session prints nothing"
        );
    }

    #[test]
    fn the_command_returns_without_waiting_for_the_index() {
        // §3.4's load-bearing property, at the boundary rather than at the seam: no IPC
        // command blocks on the index. Add a `join` to `open_vault_with` and this fails
        // by a factor of four.
        //
        // Detection power and robustness are independent knobs here, and both bounds
        // below are chosen to buy both at once (task #45, sibling of #44's wall-clock
        // flake in a different crate): a blocking call takes the full sleep, so the
        // *ratio* of sleep to threshold is what catches it, while the threshold's
        // *absolute* size is what has to survive a loaded CI runner's scheduling
        // jitter. The two constants below move together on purpose -- widening the
        // threshold alone without raising the sleep would let a fully blocking call
        // pass, which is exactly the failure mode a future "fix the flaky test" pass
        // could introduce if it touches only one side of this pair.
        struct Slow;
        impl IndexOpen for Slow {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                std::thread::sleep(Duration::from_millis(2_000));
                publish(IndexState::Ready { note_count: 1 });
            }
        }
        const NONBLOCKING_THRESHOLD: Duration = Duration::from_millis(500);

        let dir = fixture("nonblocking");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );

        let started = Instant::now();
        let opened = state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                Slow,
            )
            .expect("open");
        let cost = started.elapsed();

        assert!(
            cost < NONBLOCKING_THRESHOLD,
            "open_vault waited {cost:?} for the index actor"
        );
        assert_eq!(
            opened.index,
            IndexState::Opening { reason: None },
            "the shell paints whatever state the actor has published, which is nothing yet"
        );
        // And index_status, called immediately, must also not block.
        let started = Instant::now();
        let polled = state.index_status();
        assert!(
            started.elapsed() < NONBLOCKING_THRESHOLD,
            "index_status waited {:?} -- it reads a published value and must never block \
             on the actor",
            started.elapsed()
        );
        assert_eq!(polled.vault_id, opened.vault_id);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reading_a_note_returns_its_bytes_its_hash_and_its_size() {
        let dir = fixture("read");
        let state = state(&dir);
        let file = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");

        assert_eq!(file.path, "10-projects/serat.md");
        assert!(file.text.starts_with("---\ntype: project"));
        assert_eq!(file.hash.len(), 64);
        assert_eq!(file.bytes, file.text.len() as u64);
        assert!(
            file.mtime_ms > 1_600_000_000_000,
            "mtime_ms is unix milliseconds, not seconds: {}",
            file.mtime_ms
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_refused_rather_than_decoded() {
        // C-04 and design goal 1: a lossy read followed by a save silently rewrites the
        // user's bytes. Replace the `String::from_utf8` with `from_utf8_lossy` and this
        // fails.
        let dir = fixture("notutf8");
        let state = state(&dir);
        let err = state
            .read_file(ReadFileArgs {
                path: "broken.md".into(),
            })
            .expect_err("must refuse");
        assert!(matches!(err, IpcError::NotUtf8 { .. }), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_that_leave_the_vault_are_refused_before_any_filesystem_call() {
        let dir = fixture("escape");
        let state = state(&dir);
        for bad in [
            "../outside.md",
            "/etc/passwd",
            r"C:\Windows\system.ini",
            "a/../../b.md",
        ] {
            let err = state
                .read_file(ReadFileArgs { path: bad.into() })
                .expect_err("must refuse {bad}");
            assert!(
                matches!(err, IpcError::PathEscapesVault { .. }),
                "{bad}: {err:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_markdown_is_writable_and_the_refusal_costs_no_read() {
        // FR-BIN-19 and threat T-06, which P0 finding F-14 found unguarded one layer
        // down. The bytes of the pdf must be exactly what they were.
        let dir = fixture("notwritable");
        let state = state(&dir);
        let before = std::fs::read(dir.join("contract.pdf")).expect("read pdf");

        let err = state
            .write_file(WriteFileArgs {
                path: "contract.pdf".into(),
                text: "destroyed".into(),
                base_hash: None,
            })
            .expect_err("must refuse");
        assert!(matches!(err, IpcError::NotWritable { .. }), "{err:?}");
        assert_eq!(
            std::fs::read(dir.join("contract.pdf")).expect("read pdf"),
            before,
            "the binary was rewritten by a command that claimed to refuse"
        );

        // The refusal is on the extension, so it holds for a file that does not exist
        // either — nothing is read before the rule is applied.
        assert!(matches!(
            state.write_file(WriteFileArgs {
                path: "never/existed.png".into(),
                text: "x".into(),
                base_hash: None,
            }),
            Err(IpcError::NotWritable { .. })
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_with_the_right_hash_lands_and_a_write_with_a_stale_one_does_not() {
        let dir = fixture("stale");
        let state = state(&dir);
        let file = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");

        let written = state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: "# Serat, edited\n".into(),
                base_hash: Some(file.hash.clone()),
            })
            .expect("write");
        assert_ne!(written.hash, file.hash);
        assert_eq!(written.bytes, "# Serat, edited\n".len() as u64);
        assert_eq!(
            std::fs::read_to_string(dir.join("10-projects/serat.md")).expect("read back"),
            "# Serat, edited\n"
        );

        // The same base hash a second time is now stale, and the refusal carries the
        // hash the caller needs in order to retry (§6.1, §9.1).
        let err = state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: "# clobbered\n".into(),
                base_hash: Some(file.hash),
            })
            .expect_err("must refuse");
        match err {
            IpcError::StaleHash { current_hash, .. } => assert_eq!(current_hash, written.hash),
            other => panic!("expected StaleHash, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("10-projects/serat.md")).expect("read back"),
            "# Serat, edited\n",
            "a refused write changed the file anyway"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn creating_a_note_over_an_existing_one_is_a_stale_guard_not_an_overwrite() {
        let dir = fixture("create");
        let state = state(&dir);

        // A genuine create: no hash, no file.
        let created = state
            .write_file(WriteFileArgs {
                path: "00-inbox/today.md".into(),
                text: "# today\n".into(),
                base_hash: None,
            })
            .expect("create");
        assert_eq!(created.path, "00-inbox/today.md");
        assert!(dir.join("00-inbox/today.md").exists());

        // The same create again is refused, because `None` asserts the file is absent.
        let err = state
            .write_file(WriteFileArgs {
                path: "00-inbox/today.md".into(),
                text: "# clobbered\n".into(),
                base_hash: None,
            })
            .expect_err("must refuse");
        assert!(matches!(err, IpcError::StaleHash { .. }), "{err:?}");
        assert_eq!(
            std::fs::read_to_string(dir.join("00-inbox/today.md")).expect("read back"),
            "# today\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hash_for_a_file_that_has_been_deleted_is_not_found_rather_than_stale() {
        // The two cases differ in what the caller can do next: a stale hash resolves by
        // re-reading, a deleted file does not.
        let dir = fixture("deleted");
        let state = state(&dir);
        let err = state
            .write_file(WriteFileArgs {
                path: "never/existed.md".into(),
                text: "x".into(),
                base_hash: Some("00".repeat(32)),
            })
            .expect_err("must refuse");
        assert!(matches!(err, IpcError::NotFound { .. }), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_command_before_a_vault_is_open_is_refused_and_does_not_panic() {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        assert!(matches!(
            state.read_file(ReadFileArgs {
                path: "a.md".into(),
            }),
            Err(IpcError::VaultNotFound { .. })
        ));
        assert_eq!(
            state.index_status().state,
            IndexState::Opening { reason: None }
        );
        assert_eq!(state.index_status().vault_id, "");
    }

    #[test]
    fn each_open_vault_gets_its_own_id_so_late_events_can_be_discarded() {
        let dir = fixture("ids");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let state = with_saved_editor(state);
        let first = state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        let second = state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("reopen");
        assert_ne!(first.vault_id, second.vault_id);
        assert_eq!(state.index_status().vault_id, second.vault_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_reaches_an_installed_sink() {
        let dir = fixture("events");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        state.events.install(move |status: &IndexStatus| {
            sink.lock()
                .expect("not poisoned")
                .push(status.state.clone());
        });

        struct Rebuild;
        impl IndexOpen for Rebuild {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 3,
                    walk_complete: false,
                });
                publish(IndexState::Ready { note_count: 3 });
            }
        }

        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                Rebuild,
            )
            .expect("open");

        // The status sent after the install may still say `Opening`, and then comes
        // before the actor's own: only leading ones are dropped.
        let actors = || {
            let mut seen = seen.lock().expect("not poisoned").clone();
            let leading = seen
                .iter()
                .take_while(|state| matches!(state, IndexState::Opening { .. }))
                .count();
            seen.split_off(leading)
        };
        for _ in 0..200 {
            if matches!(actors().last(), Some(IndexState::Ready { .. })) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let seen = actors();
        assert!(
            matches!(seen.first(), Some(IndexState::Rebuilding { .. })),
            "{seen:?}"
        );
        assert!(
            matches!(seen.last(), Some(IndexState::Ready { note_count: 3 })),
            "{seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_benchmark_run_never_takes_the_note_from_the_settings_file() {
        // F-169. The hazard: a cold-start job that omitted `--open` would pass on any
        // machine whose settings file remembered a note and fail in clean CI, and the
        // local pass is the one somebody reports a number from. Delete the
        // `exit_after_ready` early return in `note_to_open` and this fails.
        let dir = fixture("benchfallback");
        let canonical = Vault::open(&dir).expect("open").root().to_path_buf();
        let mut settings = Settings::default();
        settings.remember_open(&canonical, "10-projects/serat.md");

        let bench = AppState::with_settings(
            Arc::new(Startup::begin_with(None)),
            Boot {
                exit_after_ready: true,
                ..Boot::default()
            },
            settings.clone(),
        );
        bench
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        assert_eq!(
            bench.note_to_open(),
            None,
            "a benchmark run took its note from per-machine state"
        );
        // One open vault at a time. These states share one directory with no index yet, so
        // each open rebuilds; two live actors rebuilding the same `index.db` raced, and the
        // loser died with SIGBUS in the `-shm` mapping (task #153: 3 of 60 runs of this test
        // alone, on tmpfs). `close_vault` alone does not wait for a rebuilding actor, so wait
        // for `Ready` first.
        close_once_ready(&bench);

        // The same settings, the same vault, with the flag given: the run is defined
        // by its arguments and nothing else.
        let flagged = AppState::with_settings(
            Arc::new(Startup::begin_with(None)),
            Boot {
                exit_after_ready: true,
                open: Some("10-projects/serat.md".into()),
                ..Boot::default()
            },
            settings.clone(),
        );
        flagged
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        assert_eq!(
            flagged.note_to_open().as_deref(),
            Some("10-projects/serat.md")
        );
        close_once_ready(&flagged);

        // And an ordinary session still restores where the user left off, which is the
        // behaviour the guard must not have removed.
        let session = AppState::with_settings(
            Arc::new(Startup::begin_with(None)),
            Boot::default(),
            settings,
        );
        session
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        assert_eq!(
            session.note_to_open().as_deref(),
            Some("10-projects/serat.md"),
            "the guard removed the fallback from ordinary sessions too"
        );

        close_once_ready(&session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_note_to_open_is_the_flag_first_and_the_settings_file_second() {
        let dir = fixture("lastopen");
        let mut settings = Settings::default();
        let canonical = Vault::open(&dir).expect("open").root().to_path_buf();
        settings.remember_open(&canonical, "10-projects/serat.md");

        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            settings.clone(),
        );
        assert_eq!(
            state.note_to_open(),
            None,
            "no vault open, nothing to restore"
        );
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        assert_eq!(
            state.note_to_open().as_deref(),
            Some("10-projects/serat.md")
        );
        // One open vault at a time (task #153, as in the benchmark-fallback test).
        close_once_ready(&state);

        let flagged = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot {
                open: Some("other.md".into()),
                ..Boot::default()
            },
            settings,
        );
        flagged
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        assert_eq!(flagged.note_to_open().as_deref(), Some("other.md"));

        close_once_ready(&flagged);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Create a symlink at `link` pointing at `target`, or say why we could not.
    ///
    /// Deliberately not `#[cfg(unix)]`-gated the way `serat-vault`'s own symlink tests
    /// are: those are mechanism tests, safe to skip on one platform because the
    /// property under test has no platform-specific content. These two are the
    /// **acceptance** tests for NFR-SEC-06 (task #29) — the case the requirement is
    /// written at, a symlink reached through the IPC boundary — and a security
    /// acceptance test that silently does not exist on a CI runner is worse than one
    /// that exists and says it could not run (task #29, generalising F-58's "a guard
    /// that cannot fail is worse than none" to "a test that cannot be seen not to run
    /// is worse than none"). Every platform compiles and executes these tests; only
    /// the symlink primitive, and what a missing privilege looks like, differs.
    fn make_symlink(target: &Path, link: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            // F-306: a skip is NOT acceptable here. Symlink creation on Unix needs no
            // privilege, so a failure is a real error rather than a platform limit --
            // and CI's ubuntu leg is the one place these tests genuinely execute.
            // Returning Err on Unix would let the security test report `ok` having
            // asserted nothing, which is the defect this whole task exists to close.
            std::os::unix::fs::symlink(target, link)
                .expect("symlink creation on Unix needs no privilege; a failure here is a real error, not a reason to skip a security test");
            Ok::<(), String>(())
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).map_err(|err| {
                format!(
                    "std::os::windows::fs::symlink_file failed ({err}) -- creating a \
                     symlink on Windows needs Developer Mode or an elevated process, \
                     neither of which a test runner can assume"
                )
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (target, link);
            Err("no symlink primitive is wired for this platform".to_owned())
        }
    }

    /// Print a named, greppable reason a symlink acceptance test did not run, rather
    /// than let it pass with nothing asserted. `cargo test` has no third "skipped"
    /// outcome for a plain `#[test]`, so this is the loudest signal available short of
    /// failing outright -- and failing outright would make the whole suite red on
    /// every unprivileged Windows machine for a platform limitation, not a defect.
    fn skip_loudly(test_name: &str, reason: &str) {
        eprintln!("SKIPPED {test_name}: could not create a symlink -- {reason}");
    }

    #[test]
    fn a_symlinked_note_is_refused_at_read_file_not_followed() {
        // NFR-SEC-06's acceptance criterion, exercised at the level it is written at:
        // "Given a symlink inside the vault pointing to a target outside the vault
        // root, when any read ... operation is invoked on it, then the request is
        // refused and no bytes cross the vault boundary." `serat-vault::resolve` has
        // unit tests for the mechanism; nothing until now called `read_file` -- the
        // IPC boundary the finding (task #18 finding 4, T-07) was actually about --
        // against a real symlink. F-58: a broken guard would make this return `Ok`
        // with the outside file's bytes, not merely error some other way.
        let dir = fixture("symlink-read");
        let outside = crate::test_temp_dir().join(format!(
            "serat-app-state-symlink-outside-read-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).expect("outside dir");
        let secret = outside.join("secret.md");
        std::fs::write(&secret, "outside the vault").expect("write outside");

        let link = dir.join("escape.md");
        match make_symlink(&secret, &link) {
            Ok(()) => {
                let state = state(&dir);
                let result = state.read_file(ReadFileArgs {
                    path: "escape.md".into(),
                });
                assert!(
                    matches!(result, Err(IpcError::PathEscapesVault { .. })),
                    "a symlink inside the vault was followed by read_file instead of \
                     refused: {result:?}"
                );
            }
            Err(reason) => {
                skip_loudly(
                    "a_symlinked_note_is_refused_at_read_file_not_followed",
                    &reason,
                );
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_symlinked_note_is_refused_at_write_file_and_the_target_is_untouched() {
        // The write half of the same acceptance criterion, and the sharper one: "no
        // bytes cross the vault boundary" means the file *outside* the vault must be
        // provably unchanged, not merely that write_file returned an error. write_file
        // reaches the symlink through its optimistic-lock read (rule 4) before
        // write_atomic is ever called, so this also exercises that ordering.
        //
        // `base_hash` is set to the outside target's own hash rather than left `None`.
        // With `None`, rule 4 alone would refuse an unguarded write anyway (it reads
        // as "create over something that already exists"), which would pass this test
        // for the wrong reason (F-58) and prove nothing about containment. Matching
        // the hash means that if the symlink guard were removed, the lock would be
        // satisfied by the followed read and the write would proceed to
        // `write_atomic` -- isolating containment as the only thing standing between
        // the request and the bytes outside the vault.
        let dir = fixture("symlink-write");
        let outside = crate::test_temp_dir().join(format!(
            "serat-app-state-symlink-outside-write-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).expect("outside dir");
        let secret = outside.join("secret.md");
        let original = "outside, original";
        std::fs::write(&secret, original).expect("write outside");

        let link = dir.join("escape.md");
        match make_symlink(&secret, &link) {
            Ok(()) => {
                let state = state(&dir);
                let base_hash = serat_vault::hash_bytes(original.as_bytes()).to_hex();
                let result = state.write_file(WriteFileArgs {
                    path: "escape.md".into(),
                    text: "clobbered from inside the vault".into(),
                    base_hash: Some(base_hash),
                });
                assert!(
                    matches!(result, Err(IpcError::PathEscapesVault { .. })),
                    "a symlink inside the vault was written through by write_file \
                     instead of refused: {result:?}"
                );
                assert_eq!(
                    std::fs::read_to_string(&secret).expect("read outside"),
                    original,
                    "a refused write_file changed bytes outside the vault root anyway"
                );
            }
            Err(reason) => {
                skip_loudly(
                    "a_symlinked_note_is_refused_at_write_file_and_the_target_is_untouched",
                    &reason,
                );
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_save_through_write_file_reaches_the_index_without_the_watcher() {
        // Task #90: the save path of architecture §3.1.1, landed end to end.
        //
        // A generous deadline alone would not be a test: the vault this fixture opens
        // also has a *watcher* running (§3.1.2), which would eventually index the same
        // save through the ordinary filesystem-event path and write the identical row
        // -- same table, same hash, indistinguishable at rest. A first version of this
        // test used a 5s poll and stayed green with `self.submit_to_index(&vault,
        // &path)` in `write_file` commented out, which is exactly the failure this
        // project has a name for (F-13, F-28, F-35, F-50, F-58): the assertion was
        // correct and the setup let the watcher answer for the path under test.
        //
        // The property that tells the two paths apart, by structure and not by time
        // (task #111; this used to give up after 100 ms, under the watcher's 150 ms
        // window, and failed 6 runs in 50 under load because the direct path is no
        // faster than a starved thread): the watcher's batches are consumed on the
        // vault thread, and the stage hook runs on that thread before the consume
        // loop starts. Holding the hook holds the watcher's only route to the index,
        // so any row that appears while it is held came from the save's own submit,
        // and the wait for it can be as long as a loaded host needs.
        // The open's catch-up is excluded by the fresh fixture (a rebuild refuses the
        // standalone claim), not by the hold, which only delays it up to
        // `WALK_GATE_TIMEOUT` (5 s).
        //
        // Mutations: commenting out the `self.submit_to_index(&vault, &path)` call in
        // `write_file` is caught by the `submitted` counter assertion, not by the hold.
        // The hold-specific mutant is `handle.apply` replaced by `Ok(())` inside
        // `submit_to_index`: the counter still moves, no row is written, and the wait
        // times out at 10 s. With that mutant and the hold also removed, the test
        // passes, through the watcher: which is what the hold is for.
        //
        // Reads `.serat/index.db` through rusqlite -- a connection this crate uses
        // nowhere else -- rather than through `serat_index`'s own reader, so a bug in
        // the wiring cannot also hide the assertion meant to catch it (Cargo.toml's
        // dev-dependency comment).
        let (release, held_until) = std::sync::mpsc::channel::<()>();
        let held_until = Mutex::new(held_until);
        let dir = fixture("save-reaches-index");
        let state = state_with(OpenHooks {
            on_stage: Some(Arc::new(move |stage| {
                if stage == Stage::WatcherRegistered {
                    // Returns when the sender is dropped.
                    let _ = held_until.lock().expect("hold").recv();
                }
            })),
            on_walk_start: None,
            ..OpenHooks::default()
        });
        // Re-bound after `state` so that, on a failed assertion, the sender drops (and
        // frees the held vault thread) before `state` does: locals drop in reverse
        // order, and `state`'s drop joins that thread.
        let release = release;
        state.open_vault(open_args(&dir)).expect("open");

        // Wait for the fixture's own initial rebuild to settle before writing: on a
        // vault this small the rebuild can still be reading `serat.md` when
        // `write_file` overwrites it, and then the rebuild itself indexes the new bytes
        // and the test cannot tell that from `submit_to_index` having done it. `Ready`
        // is published only once the handle slot is filled (#119), so no settling sleep
        // follows it.
        wait_ready(&state);

        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read the fixture note");

        let before = state.save_path_outcomes();

        let written = state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: "---\ntype: project\n---\n\n# Serat\n\nWired through apply().\n".into(),
                base_hash: Some(read.hash),
            })
            .expect("write");

        // F-382: the same claim the hash poll below checks against the database, made
        // against the observable counters instead -- this save must count as a real
        // submission, not as one of the two silent degradations.
        let after = state.save_path_outcomes();
        assert_eq!(
            after.submitted,
            before.submitted + 1,
            "a save with the handle ready must count as submitted: {after:?}"
        );
        assert_eq!(
            (after.handle_missing, after.writer_refused),
            (before.handle_missing, before.writer_refused),
            "waiting for Ready means this save had no reason to degrade: {after:?}"
        );

        // No barrier on the save path (§2.2), so the row may not be visible the
        // instant write_file returns -- the poll below is the harness serialising
        // deliberately to observe an async write, which §2.2 permits outside the
        // product path. It is not a substitute for design goal 2: nothing here is on
        // `write_file`'s own call stack.
        let index_db = dir.join(".serat").join("index.db");
        let mut seen_hash = None;
        wait_until(
            "the save's own row in .serat/index.db (watcher held)",
            || {
                if let Ok(conn) = rusqlite::Connection::open(&index_db) {
                    let row: rusqlite::Result<String> = conn.query_row(
                        "SELECT hash FROM notes WHERE path = ?1",
                        ["10-projects/serat.md"],
                        |row| row.get(0),
                    );
                    if let Ok(hash) = row
                        && hash == written.hash
                    {
                        seen_hash = Some(hash);
                        return true;
                    }
                }
                false
            },
        );
        assert_eq!(
            seen_hash.as_deref(),
            Some(written.hash.as_str()),
            "the row carries the hash write_file itself returned"
        );

        // Let the watcher through; the close must not wait on a held vault thread.
        drop(release);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_vault_becomes_usable_while_the_rebuild_is_still_running() {
        // §3.4's first `t_usable` precondition, pinned through the real
        // `open_vault_with` wiring rather than by calling `mark_index_settled` by
        // hand: the mark fires when the index state is *known*, not when it is good.
        //
        // Recorded as its own test by #119, because #119 makes the actor hold its
        // *terminal* state back until the handle slot is filled and the whole safety
        // of that change rests on `Rebuilding` being exempt. The index-side tests
        // prove `Rebuilding` is still published; only this one proves that publishing
        // it still makes the vault usable -- the observer installed in
        // `open_vault_with` is the link between the two, and nothing else asserted it.
        // Widen the deferral to every state and this opener, which never reaches
        // `Ready` while the assertion runs, leaves the shell waiting forever.
        struct RebuildsUntilReleased(Arc<std::sync::Barrier>);
        impl IndexOpen for RebuildsUntilReleased {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 20_000,
                    walk_complete: false,
                });
                // Still rebuilding, and still holding no handle, for as long as the
                // assertion below takes -- which is the situation §3.4 describes.
                self.0.wait();
            }
        }

        let dir = fixture("usable-mid-rebuild");
        let startup = Arc::new(Startup::begin());
        let state =
            AppState::with_settings(Arc::clone(&startup), Boot::default(), Settings::default());

        // The three `t_usable` terms this test is not about. Set first, so that when
        // the assertion runs the only outstanding term is the index one.
        startup.mark_window_created();
        startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        startup.mark_watcher(WatcherOutcome::Registered);
        startup.mark_buffer_rendered();
        startup.mark_tree_first_screen(startup.elapsed_ms(), None, None);

        let release = Arc::new(std::sync::Barrier::new(2));
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                RebuildsUntilReleased(Arc::clone(&release)),
            )
            .expect("open");

        assert!(
            startup.wait_for_usable(Duration::from_secs(5)),
            "a vault whose index is still rebuilding is usable: the shell must come \
             up on exactly the vault that needs a rebuild most (§3.4, and \
             `Startup::mark_index_settled`'s own doc). A save landing here \
             finds an empty slot and degrades to the watcher path, which is \
             design goal 5 and not a defect (F-450)"
        );

        release.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_with_no_index_handle_is_counted_not_silent() {
        // F-382: `write_file` returns `Ok` identically whether the save reached the
        // writer or the slot was empty, and the empty-slot case covers two of F-382's
        // three situations at once here -- an opener whose `into_handle` is never
        // overridden (the trait default, silent by construction) reproduces both "no
        // handle yet" and "no handle ever" without needing to win a real race.
        struct NeverProducesAHandle;
        impl IndexOpen for NeverProducesAHandle {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Ready { note_count: 1 });
                // into_handle() is not overridden: the trait default returns None.
            }
        }

        let dir = fixture("no-handle");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                NeverProducesAHandle,
            )
            .expect("open");

        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: "# edited with no handle to submit through\n".into(),
                base_hash: Some(read.hash),
            })
            .expect("write_file still succeeds -- the vault write is real regardless");

        let outcomes = state.save_path_outcomes();
        assert_eq!(
            outcomes,
            SavePathOutcomes {
                handle_missing: 1,
                writer_refused: 0,
                submitted: 0,
            },
            "a save with no handle to submit through must be counted as degraded, not \
             merely absent from the submitted count"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- refused names (FR-VLT-01, task #34, contracts/ipc.rs) ---------------------

    #[cfg(unix)]
    fn write_non_utf8_names(dir: &Path, count: usize) {
        use std::os::unix::ffi::OsStrExt as _;
        for i in 0..count {
            let mut name = format!("caf{i:05}").into_bytes();
            name.extend_from_slice(b"\xe9.md");
            std::fs::write(dir.join(std::ffi::OsStr::from_bytes(&name)), b"x").expect("fixture");
        }
    }

    #[test]
    fn refused_names_is_none_with_no_vault_and_counts_from_zero_with_one() {
        // `None` means "not counting"; it must never be confused with a count of zero,
        // or the front end shows "0 names not shown" before any vault exists.
        let bare = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        assert_eq!(bare.index_status().refused_names, None);
        assert!(bare.refused_names().is_empty());

        let dir = fixture("refused-zero");
        let state = state(&dir);
        assert_eq!(state.index_status().refused_names, Some(0));
        assert!(state.refused_names().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_status_count_and_the_list_come_from_the_same_refusal_log() {
        let dir = fixture("refused-some");
        write_non_utf8_names(&dir, 3);
        let state = state(&dir);
        // The vault thread walks after the first paint; drive the walk directly so the
        // test does not wait on that gate.
        state.vault().expect("open").walk().expect("walk");

        let status = state.index_status();
        let list = state.refused_names();
        assert_eq!(status.refused_names, Some(3), "{status:?}");
        assert_eq!(list.len(), 3, "{list:?}");
        let paths: Vec<&str> = list.iter().map(|r| r.path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted, "the list is ordered by path in byte order");
        assert!(list.iter().all(|r| !r.reason.is_empty()), "{list:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_count_and_the_list_saturate_at_the_cap_and_agree() {
        // `RefusalLog::len()` is the number of distinct stored paths; `overflowed()`
        // counts events past the cap and is deliberately not added. 1005 refused
        // names must read as exactly REFUSED_NAMES_CAP in both places.
        let dir = fixture("refused-cap");
        write_non_utf8_names(&dir, REFUSED_NAMES_CAP as usize + 5);
        let state = state(&dir);
        let vault = state.vault().expect("open");
        vault.walk().expect("walk");
        assert!(
            vault.refusals().overflowed() >= 5,
            "the fixture did not overflow the log"
        );

        assert_eq!(state.index_status().refused_names, Some(REFUSED_NAMES_CAP));
        assert_eq!(state.refused_names().len(), REFUSED_NAMES_CAP as usize);
    }

    #[cfg(unix)]
    #[test]
    fn a_deleted_refused_file_leaves_the_list_when_the_watcher_hears_of_it() {
        // Task #188: the watcher takes a deleted refused name out of the log as it
        // handles the delete, so the list and the count drop it without waiting for a walk.
        use std::os::unix::ffi::OsStrExt as _;
        let dir = fixture("refused-stale");
        let odd = dir.join(std::ffi::OsStr::from_bytes(b"gone\xe9.md"));
        std::fs::write(&odd, b"x").expect("fixture");
        // `settled_state` waits for the open's own walk to finish and the watcher to be
        // registered, so nothing else writes the log while the test deletes.
        let state = settled_state(&dir);
        let vault = state.vault().expect("open");
        vault.walk().expect("walk");
        assert_eq!(state.refused_names().len(), 1);
        // The strip hears of the change as an `index://status` event (the #144 throttle
        // may delay it, never drop the last one), so the test waits on those too.
        let statuses: Arc<Mutex<Vec<crate::ipc::IndexStatus>>> = Arc::default();
        let sink = Arc::clone(&statuses);
        state
            .events
            .install(move |status| sink.lock().expect("statuses").push(status.clone()));

        std::fs::remove_file(&odd).expect("rm");
        // Events reach the watcher's loop in the order the kernel made them, so once a
        // file created *after* the `rm` has a row in the index, the delete of the
        // refused name has been handled. No further walk is run.
        std::fs::write(dir.join("after-the-rm.md"), "# After\n").expect("sentinel");
        wait_for_row(&dir, "after-the-rm.md");
        assert!(state.refused_names().is_empty());
        assert_eq!(state.index_status().refused_names, Some(0));
        wait_until("a status event carrying refused_names == Some(0)", || {
            statuses
                .lock()
                .expect("statuses")
                .last()
                .is_some_and(|status| status.refused_names == Some(0))
        });
    }

    // -- index reads (FR-NAV-02, FR-NAV-04) -----------------------------------------

    fn wait_ready(state: &AppState) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if matches!(state.index_status().state, IndexState::Ready { .. }) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the index never became Ready: {:?}", state.index_status());
    }

    #[test]
    fn the_cache_is_not_cleaned_again_at_an_open_within_a_day() {
        let dir = fixture("daily-clean-up");
        // No worker is beside this test binary, so nothing is spawned (#189).
        let cleaners = |dir: &Path| {
            let state = gateless(dir);
            let extraction = || {
                let open = state.open_lock();
                Arc::clone(&open.as_ref().expect("open").extraction)
            };
            wait_until("the queue", || extraction().is_running());
            let count = extraction().cleaners.load(Ordering::SeqCst);
            state.close_vault();
            count
        };
        assert_eq!(cleaners(&dir), 1, "never cleaned");
        std::fs::create_dir_all(dir.join(".serat/extract")).expect("cache");
        std::fs::write(dir.join(".serat/extract/cleaned"), b"").expect("stamp");
        assert_eq!(cleaners(&dir), 0, "cleaned just now");
    }

    #[test]
    fn a_close_during_a_long_clean_up_does_not_wait_for_it() {
        let dir = fixture("close-in-clean-up");
        let state = gateless(&dir);
        let extraction = {
            let open = state.open_lock();
            Arc::clone(&open.as_ref().expect("open").extraction)
        };
        wait_until("the queue", || extraction.is_running());
        let gate = extraction.idle_gate().expect("running");
        let (started, running) = std::sync::mpsc::channel();
        // Stands for a clean-up with a great many entries: it ends only when told.
        let work = std::thread::spawn(move || {
            let long = |_: &_, end: &dyn Fn() -> bool| {
                started.send(()).expect("test");
                wait_until("to be told to end", end);
            };
            while gate.run_if_idle(long) == Some(false) {}
        });
        running.recv().expect("work");
        let closing = Instant::now();
        state.close_vault();
        let took = closing.elapsed();
        assert!(took < CLOSE_DEADLINE - Duration::from_secs(1), "{took:?}");
        work.join().expect("work");
    }

    #[test]
    fn reads_with_no_vault_open_are_refused_by_name() {
        let bare = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let search = bare.search(SearchArgs {
            query: "x".into(),
            offset: 0,
            limit: 10,
        });
        assert!(matches!(search, Err(IpcError::VaultNotFound { .. })));
        let links = bare.backlinks(NotePathArgs {
            path: "a.md".into(),
        });
        assert!(matches!(links, Err(IpcError::VaultNotFound { .. })));
    }

    #[test]
    fn search_and_backlinks_answer_from_a_ready_index_in_the_contracts_terms() {
        let dir = fixture("reads");
        std::fs::write(dir.join("alpha.md"), "# Alpha\n\nsee [[beta]]\n").expect("fixture");
        std::fs::write(dir.join("beta.md"), "# Beta\n\nzebra stripes\n").expect("fixture");
        let state = state(&dir);
        wait_ready(&state);

        let found = state
            .search(SearchArgs {
                query: "zebra".into(),
                offset: 0,
                limit: 10,
            })
            .expect("search");
        let IndexRead::Ready {
            value: SearchOutcome::Hits { items },
        } = found
        else {
            panic!("expected hits, got {found:?}");
        };
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].path, "beta.md");
        assert!(items[0].location.is_some() && items[0].snippet.is_some());

        let nothing = state
            .search(SearchArgs {
                query: "\"unbalanced".into(),
                offset: 0,
                limit: 10,
            })
            .expect("search");
        assert!(matches!(
            nothing,
            IndexRead::Ready {
                value: SearchOutcome::UnbalancedQuote
            }
        ));

        let links = state
            .backlinks(NotePathArgs {
                path: "beta.md".into(),
            })
            .expect("backlinks");
        let IndexRead::Ready { value } = links else {
            panic!("expected ready, got {links:?}");
        };
        assert_eq!(value.len(), 1, "{value:?}");
        assert_eq!(value[0].source_path, "alpha.md");
        assert!(value[0].excerpt.contains("[[beta]]"), "{value:?}");

        let bad = state.backlinks(NotePathArgs {
            path: "../x.md".into(),
        });
        assert!(matches!(bad, Err(IpcError::PathEscapesVault { .. })));
    }

    /// Hold the first search on `slot`'s connection after its statement is prepared.
    /// Returns (signalled when parked, send to release).
    fn park_first_search(
        slot: &crate::reads::SearchSlot,
        path: &Path,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (parked_tx, parked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let first = AtomicBool::new(true);
        slot.get(path)
            .expect("search connection")
            .set_after_prepare(move || {
                if first.swap(false, Ordering::SeqCst) {
                    parked_tx.send(()).expect("parked");
                    release_rx.lock().expect("lock").recv().expect("release");
                }
            });
        (parked_rx, release_tx)
    }

    fn zebra(state: &AppState) -> IndexRead<SearchOutcome> {
        state
            .search(SearchArgs {
                query: "zebra".into(),
                offset: 0,
                limit: 10,
            })
            .expect("search")
    }

    fn is_superseded(r: &IndexRead<SearchOutcome>) -> bool {
        matches!(
            r,
            IndexRead::Ready {
                value: SearchOutcome::Superseded
            }
        )
    }

    fn is_hit(r: &IndexRead<SearchOutcome>) -> bool {
        matches!(
            r,
            IndexRead::Ready {
                value: SearchOutcome::Hits { items }
            } if items.len() == 1
        )
    }

    fn wait_generation(slot: &crate::reads::SearchSlot, at_least: u64) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while slot.generation.load(std::sync::atomic::Ordering::SeqCst) < at_least {
            assert!(Instant::now() < deadline, "the search never started");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// FR-NAV-02, NFR-PRF-02, architecture 4.5. Nothing else fails if `search` stops
    /// routing through `Reader::with_search`: this does (task #52).
    #[test]
    fn a_second_search_supersedes_the_first_and_backlinks_do_not_wait() {
        let dir = fixture("supersede");
        std::fs::write(dir.join("alpha.md"), "# Alpha\n\nsee [[beta]]\n").expect("fixture");
        std::fs::write(dir.join("beta.md"), "# Beta\n\nzebra stripes\n").expect("fixture");
        let state = Arc::new(state(&dir));
        wait_ready(&state);
        let (root, _, slot, _) = state.read_context().expect("context");
        let path = serat_index::index_path(&crate::index::index_dir_for(&root));
        let (parked, release) = park_first_search(&slot, &path);

        let first = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || zebra(&state))
        };
        parked
            .recv_timeout(Duration::from_secs(30))
            .expect("A parks");

        // A holds the search lock mid-statement; backlinks use the pool, not that lock.
        let started = Instant::now();
        let links = state
            .backlinks(NotePathArgs {
                path: "beta.md".into(),
            })
            .expect("backlinks");
        assert!(matches!(links, IndexRead::Ready { .. }), "{links:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "backlinks waited on the search: {:?}",
            started.elapsed()
        );

        let second = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || zebra(&state))
        };
        // A bumped the generation to 1; B's bump makes it 2. Then A may finish.
        wait_generation(&slot, 2);
        release.send(()).expect("release");
        assert!(is_superseded(&first.join().expect("A")));
        assert!(is_hit(&second.join().expect("B")));
    }

    #[test]
    fn a_search_on_a_reopened_connection_supersedes_one_on_the_old() {
        let dir = fixture("supersede-reopen");
        std::fs::write(dir.join("beta.md"), "# Beta\n\nzebra stripes\n").expect("fixture");
        let state = Arc::new(state(&dir));
        wait_ready(&state);
        let (root, _, slot, _) = state.read_context().expect("context");
        let path = serat_index::index_path(&crate::index::index_dir_for(&root));
        let (parked, release) = park_first_search(&slot, &path);

        let first = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || zebra(&state))
        };
        parked
            .recv_timeout(Duration::from_secs(30))
            .expect("A parks");
        // A new handle arrives: the next search is on a different connection.
        slot.epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // B runs on its own connection, so it does not need A released to finish.
        assert!(is_hit(&zebra(&state)));
        wait_generation(&slot, 2);
        release.send(()).expect("release");
        assert!(is_superseded(&first.join().expect("A")));
    }

    #[test]
    fn a_read_before_the_index_is_ready_reports_the_state_instead_of_waiting() {
        // Rule 1. A scripted opener that never finishes keeps the state at `Opening`.
        struct Never;
        impl IndexOpen for Never {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _: &Path, _: &Path, _: &dyn Fn(IndexState)) {
                std::thread::sleep(Duration::from_secs(5));
            }
        }
        let dir = fixture("reads-not-ready");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                Never,
            )
            .expect("open");
        let started = Instant::now();
        let answer = state
            .search(SearchArgs {
                query: "x".into(),
                offset: 0,
                limit: 10,
            })
            .expect("search");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            matches!(
                answer,
                IndexRead::NotReady {
                    state: IndexState::Opening { reason: None }
                }
            ),
            "{answer:?}"
        );
    }

    // -- ui settings (FR-PLT-05, FR-EDT-10) ------------------------------------------

    fn settings_state(name: &str) -> (AppState, crate::TestDir) {
        let dir =
            crate::test_temp_dir().join(format!("serat-app-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.toml");
        let mut state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        state.settings_path = Some(path.clone());
        (state, crate::TestDir::within(path, dir))
    }

    #[test]
    fn ui_settings_default_to_live_preview_and_no_overrides() {
        let (state, _) = settings_state("defaults");
        let ui = state.get_ui_settings();
        assert!(ui.live_preview);
        assert!(ui.keybindings.is_empty());
    }

    #[test]
    fn set_ui_theme_persists_and_the_stored_value_is_what_is_applied() {
        let (state, path) = settings_state("theme");
        assert_eq!(state.get_ui_settings().theme, ThemeSetting::System);
        let dark = || SetUiThemeArgs {
            theme: ThemeSetting::Dark,
        };
        state.set_ui_theme(dark()).expect("set");
        let mut applied = None;
        state.apply_ui_theme(|theme| applied = Some(theme));
        assert_eq!(applied, Some(ThemeSetting::Dark));
        assert_eq!(state.get_ui_settings().theme, ThemeSetting::Dark);
        assert_eq!(
            Settings::load_from(&path).settings.ui.theme,
            ThemeSetting::Dark
        );
    }

    #[test]
    fn a_launch_restore_leaves_a_malformed_settings_file_byte_identical() {
        let (mut state, path) = settings_state("restore-untouched");
        let vault = path.with_file_name("vault");
        std::fs::create_dir_all(&vault).expect("vault");
        std::fs::write(vault.join("a.md"), "a\n").expect("note");
        // The root as the app spells it in its keys: canonical, without `\\?\`.
        let root = Vault::open(&vault)
            .expect("vault")
            .root()
            .display()
            .to_string();
        let quoted = |s: &str| toml::Value::String(s.to_owned()).to_string();
        let text = format!(
            "# mine\nlast_vault = {}\n[last_open]\n{} = \"a.md\"\n[ui]\ntheme = \"sepia\"\n",
            quoted(&root),
            quoted(&root.replace('\\', "/")),
        );
        std::fs::write(&path, &text).expect("write");
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.problems.len(), 1);
        state.settings = Mutex::new(loaded.settings);

        let remembered = state.launch_last_vault().expect("remembered vault");
        open_dir_real(&state, &remembered);
        let note = state.note_to_open().expect("remembered note");
        state.remember_open(&note).expect("remember");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), text);

        // A different note is a change, and is written.
        state.remember_open("b.md").expect("remember");
        assert_ne!(std::fs::read_to_string(&path).expect("read"), text);
        state.close_vault();
    }

    #[test]
    fn live_preview_and_keybindings_persist_through_the_toml_file() {
        let (state, path) = settings_state("persist");
        state
            .set_live_preview(SetLivePreviewArgs { enabled: false })
            .expect("set");
        for (id, change) in [
            (
                "editor.toggle-bold",
                KeybindingChange::Set {
                    key: "Mod-b".into(),
                },
            ),
            ("editor.toggle-italic", KeybindingChange::Unbind),
            (
                "editor.toggle-code",
                KeybindingChange::Set {
                    key: "Mod-e".into(),
                },
            ),
            ("editor.toggle-code", KeybindingChange::Reset),
        ] {
            state
                .set_keybinding(SetKeybindingArgs {
                    command_id: id.into(),
                    change,
                })
                .expect("set");
        }

        // A fresh process reads the same answer from the file.
        let reloaded = Settings::load_from(&path);
        assert!(reloaded.problem.is_none(), "{:?}", reloaded.problem);
        let fresh = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            reloaded.settings,
        );
        let ui = fresh.get_ui_settings();
        assert!(!ui.live_preview);
        let by_id: Vec<(&str, Option<&str>)> = ui
            .keybindings
            .iter()
            .map(|k| (k.command_id.as_str(), k.key.as_deref()))
            .collect();
        assert_eq!(
            by_id,
            vec![
                ("editor.toggle-bold", Some("Mod-b")),
                ("editor.toggle-italic", None),
            ],
            "unbound is Some-less None, and a reset leaves no entry"
        );
    }

    #[test]
    fn nonsense_bindings_are_refused_and_change_nothing() {
        let (state, path) = settings_state("nonsense");
        for (id, change) in [
            ("", KeybindingChange::Unbind),
            ("has space", KeybindingChange::Unbind),
            ("ok.id", KeybindingChange::Set { key: String::new() }),
            ("ok.id", KeybindingChange::Set { key: "a\nb".into() }),
            ("x".repeat(500).leak(), KeybindingChange::Unbind),
        ] {
            let err = state
                .set_keybinding(SetKeybindingArgs {
                    command_id: id.into(),
                    change,
                })
                .expect_err("refused");
            assert!(matches!(err, IpcError::Io { .. }), "{err:?}");
        }
        assert!(state.get_ui_settings().keybindings.is_empty());
        assert!(!path.exists(), "a refused change wrote the file");
    }

    #[test]
    fn a_failed_write_leaves_the_old_value_in_memory() {
        let (mut state, path) = settings_state("unwritable");
        // A file where the directory should be makes the write fail.
        std::fs::create_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
        std::fs::write(path.parent().unwrap(), b"not a dir").unwrap();
        state.settings_path = Some(path.to_path_buf());
        let err = state
            .set_live_preview(SetLivePreviewArgs { enabled: false })
            .expect_err("unwritable");
        assert!(matches!(err, IpcError::Io { .. }), "{err:?}");
        assert!(state.get_ui_settings().live_preview);
    }

    // -- task #18c: the tree stream and the editor-buffer commands, through AppState --

    type TreeLog = Arc<Mutex<Vec<crate::ipc::TreeMessage>>>;

    fn collecting_sender() -> (TreeSender, TreeLog) {
        let log: TreeLog = Arc::default();
        let sink = Arc::clone(&log);
        (
            Arc::new(move |message| {
                sink.lock().expect("log").push(message);
                true
            }),
            log,
        )
    }

    /// Close `state`'s vault once its index has finished opening. `close_vault` does not wait
    /// for an actor that is still rebuilding: it detaches it into this `AppState`'s own
    /// registry, which the next `AppState` never sees (task #153). Waiting for `Ready` is what
    /// makes "one vault open at a time" true for tests that open one directory in several
    /// states.
    fn close_once_ready(state: &AppState) {
        wait_until("the index to be Ready before closing", || {
            matches!(state.index_status().state, IndexState::Ready { .. })
        });
        state.close_vault();
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    fn settled(log: &TreeLog) -> bool {
        log.lock()
            .expect("log")
            .iter()
            .any(|m| matches!(m, crate::ipc::TreeMessage::WalkSettled { .. }))
    }

    fn gateless(dir: &Path) -> AppState {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO);
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        state
    }

    #[test]
    fn open_tree_with_no_vault_is_refused_by_name() {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        let (send, _) = collecting_sender();
        assert!(matches!(
            state.open_tree(send),
            Err(IpcError::VaultNotFound { .. })
        ));
        assert!(state.tree_marks().is_none());
        state.mark_tree(&MarkTreeArgs {
            mark: crate::ipc::TreeMark::Complete,
            entries_in_model: 0,
            root_applied_ms: None,
            sent_ms: None,
        });
    }

    #[test]
    fn a_ready_index_populates_the_tree_and_the_walk_then_settles_it() {
        // The warm path end to end: the real index file, the real `read_tree_rows`.
        let dir = fixture("tree-warm");
        let state = gateless(&dir);
        wait_ready(&state);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));

        let log = log.lock().expect("log");
        assert!(matches!(
            &log[0],
            crate::ipc::TreeMessage::Listing { dir, .. } if dir.is_empty()
        ));
        let complete = log
            .iter()
            .find_map(|m| match m {
                crate::ipc::TreeMessage::Complete { entries, source } => Some((*entries, *source)),
                _ => None,
            })
            .expect("complete");
        // serat.md, broken.md (indexed or not, the tree lists what the index holds and
        // the walk corrects the rest) -- the source is the point.
        assert_eq!(complete.1, crate::ipc::TreeSource::Index);
        drop(log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_index_that_is_not_ready_leaves_the_walk_to_populate_alone() {
        struct NeverReady;
        impl IndexOpen for NeverReady {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _: &Path, _: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 10,
                    walk_complete: false,
                });
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        let dir = fixture("tree-cold");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO);
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                NeverReady,
            )
            .expect("open");
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        assert!(log.lock().expect("log").iter().any(|m| matches!(
            m,
            crate::ipc::TreeMessage::Complete {
                source: crate::ipc::TreeSource::Walk,
                ..
            }
        )));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_watcher_reaches_the_tree_as_one_upsert_and_one_remove() {
        // FR-VLT-04 through the real watcher and the vault thread's consumer.
        let dir = fixture("tree-live");
        let state = gateless(&dir);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        let before = log.lock().expect("log").len();

        std::fs::write(dir.join("arrived.md"), "# arrived\n").expect("write");
        wait_until("the upsert", || {
            log.lock()
                .expect("log")
                .iter()
                .skip(before)
                .any(|m| matches!(m, crate::ipc::TreeMessage::Upsert { entry, .. } if entry.name == "arrived.md"))
        });
        std::fs::remove_file(dir.join("arrived.md")).expect("rm");
        wait_until("the remove", || {
            log.lock().expect("log").iter().skip(before).any(|m| {
                matches!(m, crate::ipc::TreeMessage::Remove { name, .. } if name == "arrived.md")
            })
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mark_tree_is_stamped_only_after_the_stream_sent_what_it_claims() {
        let dir = fixture("tree-marks");
        let state = gateless(&dir);
        let first = MarkTreeArgs {
            mark: crate::ipc::TreeMark::FirstScreen,
            entries_in_model: 0,
            root_applied_ms: None,
            sent_ms: None,
        };
        state.mark_tree(&first);
        assert_eq!(state.tree_marks().expect("marks").rejected, 1);

        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        state.mark_tree(&first);
        state.mark_tree(&MarkTreeArgs {
            mark: crate::ipc::TreeMark::Complete,
            entries_in_model: 3,
            root_applied_ms: None,
            sent_ms: None,
        });
        let marks = state.tree_marks().expect("marks");
        assert!(marks.first_screen_ms.is_some() && marks.complete_ms.is_some());
        assert_eq!(marks.entries_in_model, Some(3));
        assert!(marks.empty_folders.is_some(), "WalkSummary is reported");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Task #141. Mutant, run by hand: dropping the `mark_tree_first_screen` call in
    // `AppState::mark_tree` leaves the trace without a tree and the final assertions fail.
    #[test]
    fn the_cold_start_trace_takes_its_tree_term_from_the_streams_first_screen_mark() {
        let dir = fixture("tree-trace");
        let state = gateless(&dir);
        let first = MarkTreeArgs {
            mark: crate::ipc::TreeMark::FirstScreen,
            entries_in_model: 0,
            root_applied_ms: None,
            sent_ms: None,
        };
        // Everything but the tree.
        state.startup.mark_window_created();
        state
            .startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        state.startup.mark_index_settled();
        state.startup.mark_watcher(WatcherOutcome::Registered);
        state.startup.mark_buffer_rendered();

        // A mark the stream has not earned is rejected and gives the trace no tree.
        state.mark_tree(&first);
        let err = state.startup.trace().expect_err("no tree yet");
        assert!(err.because.contains("tree"), "{err}");

        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        state.mark_tree(&first);
        let recorded = state
            .tree_marks()
            .expect("marks")
            .first_screen_ms
            .expect("first screen");
        let trace = state.startup.trace().expect("complete");
        assert!(trace.tree);
        assert!(
            (trace.t0_to_tree_first_screen_ms - recorded).abs() < f64::EPSILON,
            "the trace says {} but the stream recorded {recorded}",
            trace.t0_to_tree_first_screen_ms
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Task #68 with #141: a reloaded webview joins the tree session, its first-screen mark is
    // accepted for the new channel, and the cold-start trace keeps the first channel's figure.
    #[test]
    fn a_second_open_tree_replays_and_its_mark_does_not_move_the_cold_start_trace() {
        let dir = fixture("tree-reload");
        let state = gateless(&dir);
        let first = MarkTreeArgs {
            mark: crate::ipc::TreeMark::FirstScreen,
            entries_in_model: 0,
            root_applied_ms: None,
            sent_ms: None,
        };
        state.startup.mark_window_created();
        state
            .startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        state.startup.mark_index_settled();
        state.startup.mark_watcher(WatcherOutcome::Registered);
        state.startup.mark_buffer_rendered();

        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        state.mark_tree(&first);
        let cold_start = state
            .startup
            .trace()
            .expect("complete")
            .t0_to_tree_first_screen_ms;

        // The webview reloads: a second channel for the same vault.
        std::thread::sleep(Duration::from_millis(20));
        let (send, reloaded) = collecting_sender();
        state.open_tree(send).expect("reload");
        wait_until("the replayed WalkSettled", || settled(&reloaded));
        assert_eq!(
            log.lock().expect("log").len(),
            reloaded.lock().expect("log").len(),
            "the replay is the same stream, not a second walk's"
        );
        state.mark_tree(&first);
        assert!(
            state.tree_marks().expect("marks").first_screen_ms.is_some(),
            "the first_screen mark after a replay is accepted"
        );
        let after = state
            .startup
            .trace()
            .expect("complete")
            .t0_to_tree_first_screen_ms;
        assert!(
            (after - cold_start).abs() < f64::EPSILON,
            "the replayed mark moved the cold-start term: {cold_start} -> {after}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_patch_save_is_submitted_to_the_index_like_any_other_write() {
        let dir = fixture("save-patch");
        let state = state(&dir);
        wait_ready(&state);
        std::thread::sleep(Duration::from_millis(50));
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        let buffer = NoteBufferArgs {
            path: "10-projects/serat.md".into(),
            base_hash: read.hash.clone(),
        };
        state.note_opened(&buffer).expect("opened");
        let before = state.save_path_outcomes();
        let written = state
            .save_patch(&SavePatchArgs {
                path: "10-projects/serat.md".into(),
                base_hash: read.hash,
                patches: vec![Patch {
                    from: crate::ipc::Pos { line: 4, col: 2 },
                    to: crate::ipc::Pos { line: 4, col: 7 },
                    insert: "Patched".into(),
                }],
            })
            .expect("save");
        assert_eq!(
            std::fs::read_to_string(dir.join("10-projects/serat.md")).expect("read"),
            "---\ntype: project\n---\n\n# Patched\n"
        );
        assert_eq!(
            state.save_path_outcomes().submitted,
            before.submitted + 1,
            "a patch save is a write, so the index hears about it"
        );
        // A second save on the returned hash is accepted: the base moved with the save.
        state
            .save_patch(&SavePatchArgs {
                path: "10-projects/serat.md".into(),
                base_hash: written.hash,
                patches: vec![],
            })
            .expect("no-op save on the new base");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_made_by_another_tool_reaches_the_event_sink_for_an_open_note_only() {
        let dir = fixture("external-change");
        let state = gateless(&dir);
        let seen: Arc<Mutex<Vec<crate::ipc::ExternalChange>>> = Arc::default();
        let sink = Arc::clone(&seen);
        state
            .events
            .install_external(move |change| sink.lock().expect("seen").push(change.clone()));
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .note_opened(&NoteBufferArgs {
                path: "10-projects/serat.md".into(),
                base_hash: read.hash.clone(),
            })
            .expect("opened");

        // The watcher is registered before the walk ends, so a settled tree means it is live.
        let (send, tree) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&tree));

        // Not open: no event however the watcher sees it. Not "wait a while and see
        // nothing": the index row for broken.md carries the final hash only once the
        // batch that held it has been through every `Live::path_changed` (the editor's
        // included) and `paths_changed`, on the one vault thread. So after this wait the
        // editor has provably had its say about broken.md, and any event for it is in
        // `seen` already.
        wait_ready(&state);
        let valid = "now valid\n";
        std::fs::write(dir.join("broken.md"), valid).expect("write");
        let valid_hash = serat_vault::hash_bytes(valid.as_bytes()).to_hex();
        wait_until("the index to hold broken.md's final bytes", || {
            index_hash(&dir, "broken.md").as_deref() == Some(valid_hash.as_str())
        });

        let edited = "---\ntype: project\n---\n\n# Serat, edited elsewhere\n";
        let edited_hash = serat_vault::hash_bytes(edited.as_bytes()).to_hex();
        std::fs::write(dir.join("10-projects/serat.md"), edited).expect("external edit");
        // `fs::write` is a truncate and then a write. Starved between the two for longer
        // than the 150 ms window, the watcher flushes the empty file as its own change
        // and the final bytes follow as a second one (each correct, each from the
        // registry's newest base). So the wait is for the event that carries the final
        // hash, never for the first event, and the assertions hold for any such chain.
        wait_until("note://external-change carrying the final hash", || {
            seen.lock().expect("seen").iter().any(|change| {
                matches!(change, crate::ipc::ExternalChange::Changed { new_hash, .. }
                    if new_hash == &edited_hash)
            })
        });
        let seen = seen.lock().expect("seen");
        assert!(
            seen.iter().all(|change| matches!(
                change,
                crate::ipc::ExternalChange::Changed { path, .. } if path == "10-projects/serat.md"
            )),
            "only the open note is announced: {seen:?}"
        );
        assert!(matches!(
            &seen[0],
            crate::ipc::ExternalChange::Changed { base_hash, .. } if base_hash == &read.hash
        ));
        // Each change starts from where the last one ended: the registry advanced.
        for pair in seen.windows(2) {
            if let (
                crate::ipc::ExternalChange::Changed { new_hash, .. },
                crate::ipc::ExternalChange::Changed { base_hash, .. },
            ) = (&pair[0], &pair[1])
            {
                assert_eq!(new_hash, base_hash, "{seen:?}");
            }
        }
        drop(seen);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- external changes, index://changed, the open sequence, close (task #18c) ----

    fn index_hash(dir: &Path, path: &str) -> Option<String> {
        let conn = rusqlite::Connection::open(dir.join(".serat").join("index.db")).ok()?;
        conn.query_row("SELECT hash FROM notes WHERE path = ?1", [path], |row| {
            row.get(0)
        })
        .ok()
    }

    fn wait_for_row(dir: &Path, path: &str) -> String {
        let mut found = None;
        wait_until(&format!("a row for {path}"), || {
            found = index_hash(dir, path);
            found.is_some()
        });
        found.expect("row")
    }

    fn collect_changed(state: &AppState) -> Arc<Mutex<Vec<crate::ipc::IndexChanged>>> {
        let seen: Arc<Mutex<Vec<crate::ipc::IndexChanged>>> = Arc::default();
        let sink = Arc::clone(&seen);
        state
            .events
            .install_changed(move |event| sink.lock().expect("seen").push(event.clone()));
        seen
    }

    /// Open `dir`, wait for `Ready`, and for the tree walk (and so the watcher) to settle.
    fn settled_state(dir: &Path) -> AppState {
        let state = gateless(dir);
        wait_ready(&state);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        // The catch-up runs on its own thread after the walk; it has nothing to do on
        // a fresh index, so a short pause is enough for it to finish and stop.
        std::thread::sleep(Duration::from_millis(100));
        state
    }

    #[test]
    fn an_edit_made_by_another_tool_is_indexed_and_announced_as_index_changed() {
        // Architecture 3.1.2 step 1 and step 6, end to end: the watcher's batch goes
        // through one Reconciler::index_paths and the front end is told.
        let dir = fixture("consumer-external");
        let state = gateless(&dir);
        let seen = collect_changed(&state);
        wait_ready(&state);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        std::thread::sleep(Duration::from_millis(100));
        let before = seen.lock().expect("seen").len();

        std::fs::write(dir.join("external.md"), "# Written by another tool\n").expect("write");
        let hash = wait_for_row(&dir, "external.md");
        assert_eq!(hash.len(), 64);
        wait_until("index://changed", || {
            seen.lock().expect("seen").len() > before
        });

        let seen = seen.lock().expect("seen");
        let latest = seen.last().expect("an event");
        assert_eq!(latest.vault_id, state.index_status().vault_id);
        assert!(latest.generation >= 1);
        assert!(
            seen.windows(2).all(|w| w[0].generation < w[1].generation),
            "generations are strictly increasing: {seen:?}"
        );
        drop(seen);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn our_own_save_is_announced_once_and_its_echo_says_nothing() {
        // The save path calls ChangeSignal.changed after its submit; the watcher's
        // event for the same (path, hash) is an echo and must not announce again.
        let dir = fixture("consumer-echo");
        let state = settled_state(&dir);
        let seen = collect_changed(&state);

        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: "---\ntype: project\n---\n\n# Serat, saved by us\n".into(),
                base_hash: Some(read.hash),
            })
            .expect("write");
        wait_until("the save's own index://changed", || {
            !seen.lock().expect("seen").is_empty()
        });
        // Long enough for the 150 ms coalescing window and a consumer turn.
        std::thread::sleep(Duration::from_millis(600));
        let seen = seen.lock().expect("seen");
        assert_eq!(seen.len(), 1, "the echo announced again: {seen:?}");
        drop(seen);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_moved_into_the_vault_is_reconciled_as_a_subtree() {
        // VaultEvent::DirChanged: the platform lists nothing beneath it.
        let dir = fixture("consumer-dir");
        let state = settled_state(&dir);
        let staging = dir.with_file_name(format!(
            "{}-staging",
            dir.file_name().expect("name").to_string_lossy()
        ));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("moved/inner")).expect("staging");
        std::fs::write(staging.join("moved/a.md"), "# a\n").expect("staging");
        std::fs::write(staging.join("moved/inner/b.md"), "# b\n").expect("staging");

        std::fs::rename(staging.join("moved"), dir.join("moved")).expect("move in");
        wait_for_row(&dir, "moved/a.md");
        wait_for_row(&dir, "moved/inner/b.md");

        // And moved away again: every row beneath it leaves.
        std::fs::rename(dir.join("moved"), staging.join("moved-again")).expect("move out");
        wait_until("the rows to leave", || {
            index_hash(&dir, "moved/a.md").is_none()
                && index_hash(&dir, "moved/inner/b.md").is_none()
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&staging);
    }

    // -- task #69: the background index check. (A rebuild waiting for a running check is
    // pinned in `quick_check::tests`; the save-path touch is redundant with the watcher's
    // reconciliation touch, so removing it alone does not fail the test below.) ------

    fn checking_state(dir: &Path) -> AppState {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_check_timing(Duration::from_millis(100), Duration::from_millis(100));
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        state
    }

    fn check_runs(state: &AppState) -> u64 {
        state
            .open_lock()
            .as_ref()
            .map_or(0, |open| open.checks.runs())
    }

    /// A vault whose previous session ended uncleanly: closed (so no writer or lock is left in
    /// this process) and then its clean-close marker cleared, which is what a crash leaves.
    fn unclean_vault(name: &str) -> crate::TestDir {
        let dir = fixture(name);
        let state = gateless(&dir);
        wait_ready(&state);
        std::thread::sleep(Duration::from_millis(50));
        state.close_vault();
        drop(state);
        let conn =
            rusqlite::Connection::open(dir.join(".serat").join("index.db")).expect("open index");
        conn.execute("UPDATE index_meta SET clean_close = 0 WHERE id = 1", [])
            .expect("clear the marker");
        drop(conn);
        dir
    }

    #[test]
    fn an_unclean_open_runs_the_index_check_exactly_once_and_a_clean_one_never() {
        let dir = unclean_vault("check-once");
        let state = checking_state(&dir);
        wait_until("the check", || check_runs(&state) == 1);
        // Idle, spaced and long past both: it does not run again.
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(check_runs(&state), 1);
        assert_eq!(
            state.index_status().index_check_problems,
            None,
            "a clean index"
        );
        state.close_vault();

        // The close above was clean: the next open schedules nothing.
        let state = checking_state(&dir);
        wait_ready(&state);
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(check_runs(&state), 0, "a clean open ran the check");
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Mutant, run by hand: dropping the `Problems` arm's `rebuild_open_index` call leaves the
    // problems fact set and the index unrebuilt, so the Ready-and-cleared wait times out.
    #[test]
    fn a_damaged_page_is_found_after_an_unclean_open_and_the_index_is_rebuilt() {
        let dir = unclean_vault("check-corrupt");
        let index_db = dir.join(".serat").join("index.db");
        {
            let conn = rusqlite::Connection::open(&index_db).expect("open");
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .expect("checkpoint");
            let (root, page): (i64, i64) = (
                conn.query_row(
                    "SELECT rootpage FROM sqlite_master WHERE name = 'links'",
                    [],
                    |r| r.get(0),
                )
                .expect("rootpage"),
                conn.query_row("PRAGMA page_size", [], |r| r.get(0))
                    .expect("page size"),
            );
            drop(conn);
            let mut bytes = std::fs::read(&index_db).expect("read");
            let start = usize::try_from((root - 1) * page).expect("offset");
            for byte in &mut bytes[start..start + usize::try_from(page).expect("size")] {
                *byte = 0xFF;
            }
            std::fs::write(&index_db, bytes).expect("damage");
        }
        assert!(matches!(
            serat_index::quick_check(&dir.join(".serat")),
            Ok(serat_index::QuickCheck::Problems(_))
        ));

        let seen: Arc<Mutex<Vec<crate::ipc::IndexStatus>>> = Arc::default();
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_check_timing(Duration::from_millis(100), Duration::from_millis(100));
        let sink = Arc::clone(&seen);
        state
            .events
            .install(move |status| sink.lock().expect("seen").push(status.clone()));
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");

        wait_until("the check to find the damage", || {
            seen.lock()
                .expect("seen")
                .iter()
                .any(|s| s.index_check_problems.is_some())
        });
        wait_until(
            "the rebuilt index to be Ready with the fact cleared",
            || {
                let status = state.index_status();
                matches!(status.state, IndexState::Ready { .. })
                    && status.index_check_problems.is_none()
            },
        );
        // The rebuild's reason names the damage, and the index is whole again.
        assert!(seen.lock().expect("seen").iter().any(|s| matches!(
            s.state,
            IndexState::Rebuilding {
                reason: crate::ipc::RebuildReason::Corrupt,
                ..
            }
        )));
        assert!(matches!(
            serat_index::quick_check(&dir.join(".serat")),
            Ok(serat_index::QuickCheck::Clean)
        ));
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Task #69 review. Mutant, run by hand: removing the touch in `submit_to_index` leaves
    // `idle_for` large right after the save, because the watcher's reconciliation (which also
    // touches) only runs about 150 ms later.
    #[test]
    fn a_save_touches_the_writer_activity_clock_at_once() {
        let dir = fixture("activity-touch");
        let state = gateless(&dir);
        wait_ready(&state);
        std::thread::sleep(Duration::from_millis(1500));
        let idle = |state: &AppState| {
            state
                .open_lock()
                .as_ref()
                .map(|open| open.indexer.activity().idle_for())
                .expect("open")
        };
        assert!(
            idle(&state) >= Duration::from_millis(500),
            "the clock was not idle before the save: {:?}",
            idle(&state)
        );
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: format!("{}\n", read.text.trim_end()),
                base_hash: Some(read.hash),
            })
            .expect("save");
        assert!(
            idle(&state) < Duration::from_millis(100),
            "a save did not touch the activity clock: idle {:?}",
            idle(&state)
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_postpone_the_index_check_until_the_writer_is_idle() {
        let dir = unclean_vault("check-save");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_check_timing(Duration::from_millis(1500), Duration::from_millis(100));
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        wait_ready(&state);
        // Saves every 100 ms for 2.5 s: the check (1.5 s idle) cannot start meanwhile.
        let until = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < until {
            let read = state
                .read_file(ReadFileArgs {
                    path: "10-projects/serat.md".into(),
                })
                .expect("read");
            state
                .write_file(WriteFileArgs {
                    path: "10-projects/serat.md".into(),
                    text: format!("{}\n", read.text.trim_end()),
                    base_hash: Some(read.hash),
                })
                .expect("save");
            assert_eq!(check_runs(&state), 0, "the check ran during a save");
            std::thread::sleep(Duration::from_millis(100));
        }
        wait_until("the check once it was quiet", || check_runs(&state) == 1);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `IndexHandle::open`, retried while another holder (a dropped state's lingering
    /// threads) still has `index.lock`; panics after 60 s with the elapsed time and the
    /// last error.
    fn open_index_when_free(index_dir: &Path) -> serat_index::IndexHandle {
        let started = Instant::now();
        loop {
            match serat_index::IndexHandle::open(index_dir) {
                Ok(handle) => return handle,
                Err(err @ serat_core::IndexError::HeldByAnotherProcess { .. })
                    if started.elapsed() < Duration::from_secs(60) =>
                {
                    let _ = err;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("reopen failed after {:?}: {err:?}", started.elapsed()),
            }
        }
    }

    #[test]
    fn closing_the_vault_makes_the_next_open_clean_and_not_closing_does_not() {
        let dir = fixture("close-clean");
        {
            let state = settled_state(&dir);
            state.close_vault();
            state.close_vault(); // idempotent
        }
        let handle = serat_index::IndexHandle::open(&dir.join(".serat")).expect("reopen");
        assert!(
            !handle.opened_after_unclean_shutdown(),
            "a closed vault must read as a clean shutdown"
        );
        drop(handle);

        // The same vault, opened and dropped without a close, reads as unclean.
        {
            let state = gateless(&dir);
            wait_ready(&state);
            std::thread::sleep(Duration::from_millis(50));
        }
        // Dropping the state is not a close: the index handle (and `index.lock`) lives
        // until the last background thread holding the slot lets go, which on a loaded
        // Windows runner outlasted this open (task #224). Retry under the 60 s ceiling;
        // the unclean-marker assertion below is unchanged. The open after a real
        // `close_vault` above stays strict: after a settled open (as here) its completion
        // implies the lock is released; an actor still opening is detached and releases it
        // later (task #96).
        let handle = open_index_when_free(&dir.join(".serat"));
        assert!(
            handle.opened_after_unclean_shutdown(),
            "without close() the session reads as unclean"
        );
        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_save_is_submitted_before_the_close_and_none_follows_it() {
        // Close takes the open-vault lock exclusively; every save holds it shared across
        // its write and its submit. Whatever returned Ok before the close is in the
        // index when close() returns, and nothing is accepted after it.
        let dir = fixture("close-after-saves");
        let state = Arc::new(settled_state(&dir));
        let last_ok: Arc<Mutex<Option<String>>> = Arc::default();
        let writer = {
            let state = Arc::clone(&state);
            let last_ok = Arc::clone(&last_ok);
            std::thread::spawn(move || {
                let mut base = state
                    .read_file(ReadFileArgs {
                        path: "10-projects/serat.md".into(),
                    })
                    .expect("read")
                    .hash;
                for n in 0..2000 {
                    match state.write_file(WriteFileArgs {
                        path: "10-projects/serat.md".into(),
                        text: format!("# save {n}\n"),
                        base_hash: Some(base.clone()),
                    }) {
                        Ok(written) => {
                            base = written.hash.clone();
                            *last_ok.lock().expect("last") = Some(written.hash);
                        }
                        Err(IpcError::VaultNotFound { .. }) => return true,
                        Err(other) => panic!("unexpected: {other:?}"),
                    }
                }
                false
            })
        };
        wait_until("some saves", || last_ok.lock().expect("last").is_some());
        state.close_vault();
        let refused_after_close = writer.join().expect("writer");
        assert!(
            refused_after_close,
            "the writer finished before the close; raise the count"
        );

        let last = last_ok.lock().expect("last").clone().expect("a save");
        assert_eq!(
            index_hash(&dir, "10-projects/serat.md"),
            Some(last),
            "the last accepted save must be in the index once close() has returned"
        );
        let handle = serat_index::IndexHandle::open(&dir.join(".serat")).expect("reopen");
        assert!(!handle.opened_after_unclean_shutdown());
        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_another_vault_closes_the_first_cleanly() {
        let first = fixture("close-switch-a");
        let second = fixture("close-switch-b");
        let state = with_saved_editor(gateless(&first));
        wait_ready(&state);
        std::thread::sleep(Duration::from_millis(50));
        state
            .open_vault(OpenVaultArgs {
                root: second.display().to_string(),
            })
            .expect("open the second");
        let handle = serat_index::IndexHandle::open(&first.join(".serat")).expect("reopen");
        assert!(!handle.opened_after_unclean_shutdown());
        drop(handle);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    /// Open `dir` and close it cleanly, so the next open is warm.
    fn open_and_close_cleanly(dir: &Path) {
        let state = settled_state(dir);
        state.close_vault();
    }

    fn change_while_closed(dir: &Path) {
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("appeared.md"), "# appeared\n").expect("write");
        std::fs::write(
            dir.join("10-projects/serat.md"),
            "---\ntype: project\n---\n\n# Serat, changed while closed\n",
        )
        .expect("write");
        std::fs::remove_file(dir.join("broken.md")).expect("remove");
    }

    /// An opener whose open check takes `.1` ms, so the index is `Opening` meanwhile.
    struct Slow(SeratIndexOpen, u64);
    impl IndexOpen for Slow {
        fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
            std::thread::sleep(Duration::from_millis(self.1));
            self.0.open(root, dir, publish);
        }
        fn into_handle(self) -> Option<serat_index::IndexHandle> {
            self.0.into_handle()
        }
        fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
            self.0.install_commit_observer(observer);
        }

        fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
            self.0.expect_folder(folder);
        }
    }

    fn state_with(hooks: OpenHooks) -> AppState {
        AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_open_hooks(hooks)
    }

    fn open_args(dir: &Path) -> OpenVaultArgs {
        OpenVaultArgs {
            root: dir.display().to_string(),
        }
    }

    #[test]
    fn the_warm_open_after_a_clean_shutdown_still_compares_mtimes() {
        // ADR-0015 section 2 as ruled: the open compares mtimes whatever the last
        // shutdown was; `clean_close` only schedules the background quick_check.
        let dir = fixture("open-catch-up");
        open_and_close_cleanly(&dir);
        let before = index_hash(&dir, "10-projects/serat.md").expect("indexed");
        change_while_closed(&dir);

        let state = state_with(OpenHooks::default());
        let rebuilt = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&rebuilt);
        state.events.install(move |status| {
            if matches!(status.state, IndexState::Rebuilding { .. }) {
                flag.store(true, Ordering::SeqCst);
            }
        });
        state.open_vault(open_args(&dir)).expect("open");
        wait_ready(&state);
        assert!(
            !rebuilt.load(Ordering::SeqCst),
            "a rebuild would be the reconciliation, not the catch-up"
        );
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        wait_for_row(&dir, "appeared.md");
        wait_until("the deleted note to leave", || {
            index_hash(&dir, "broken.md").is_none()
        });
        wait_until("the changed note to be re-indexed", || {
            index_hash(&dir, "10-projects/serat.md").is_some_and(|hash| hash != before)
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_vault_opened_with_no_open_tree_still_catches_up() {
        // FR-VLT-04: nothing in the product need call open_tree for a vault to
        // reconcile what changed while it was closed.
        let dir = fixture("open-catch-up-no-tree");
        open_and_close_cleanly(&dir);
        change_while_closed(&dir);
        let state = gateless(&dir);
        wait_for_row(&dir, "appeared.md");
        wait_until("the deleted note to leave", || {
            index_hash(&dir, "broken.md").is_none()
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_open_tree_that_arrives_before_the_index_is_ready_still_catches_up() {
        let dir = fixture("open-catch-up-early-tree");
        open_and_close_cleanly(&dir);
        change_while_closed(&dir);
        let state = state_with(OpenHooks::default());
        state
            .open_vault_with(open_args(&dir), Slow(SeratIndexOpen::default(), 400))
            .expect("open");
        assert!(matches!(
            state.index_status().state,
            IndexState::Opening { .. }
        ));
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        wait_for_row(&dir, "appeared.md");
        wait_until("the deleted note to leave", || {
            index_hash(&dir, "broken.md").is_none()
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_open_tree_calls_make_one_walk_with_one_catch_up_and_it_is_the_trees() {
        let dir = fixture("open-catch-up-once");
        open_and_close_cleanly(&dir);
        let starts: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let recorded = Arc::clone(&starts);
        let state = state_with(OpenHooks {
            on_stage: None,
            on_walk_start: Some(Arc::new(move |who| {
                recorded.lock().expect("starts").push(who)
            })),
            ..OpenHooks::default()
        });
        // Both streams are opened while the index is still Opening, so the tree is
        // attached before the application's own trigger can claim: the claimed walk
        // must be the tree's, and the second stream must not start another.
        state
            .open_vault_with(open_args(&dir), Slow(SeratIndexOpen::default(), 300))
            .expect("open");
        let (first, log) = collecting_sender();
        state.open_tree(first).expect("open_tree");
        let (second, log2) = collecting_sender();
        state.open_tree(second).expect("open_tree again");
        wait_until("WalkSettled", || settled(&log) || settled(&log2));
        wait_until("the second stream", || settled(&log2));
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(*starts.lock().expect("starts"), ["tree"]);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_no_index_open_with_no_tree_still_marks_walk_complete_under_the_bench_flag() {
        // --exit-after-walk on a vault whose index is rebuilt: the claim is refused (the
        // rebuild is the reconciliation), and the walk mark must still arrive.
        let dir = fixture("bench-walk-no-index");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot {
                exit_after_walk: true,
                ..Boot::default()
            },
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO);
        // The walk mark comes from the vault walker's thread and the `Rebuilding` event from
        // the index actor's, so the mark can be taken before the event is delivered: reading
        // a flag the moment the mark lands is a race (task #129, seen under load in the #115
        // gate). The transition is awaited on a channel instead, with a deadline, so the
        // test passes when the event is published at all and fails when it never is.
        let (seen, rebuilding) = std::sync::mpsc::channel::<()>();
        let seen = Mutex::new(seen);
        state.events.install(move |status| {
            if matches!(status.state, IndexState::Rebuilding { .. }) {
                let _ = seen.lock().expect("sender").send(());
            }
        });
        state.open_vault(open_args(&dir)).expect("open");
        assert!(
            state
                .startup
                .wait_for_walk_complete(Duration::from_secs(20)),
            "no walk mark"
        );
        assert!(
            rebuilding.recv_timeout(Duration::from_secs(10)).is_ok(),
            "this test is about the rebuilt-index case, so a Rebuilding must be published"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_catch_up_window_starts_no_later_than_the_watcher_registering() {
        // Task #78: the stamp the open's catch-up records predates `WatcherRegistered`. This
        // guards against stamping at the walk's start (#66's interim); the exact "just
        // before arming" position is the code's, not pinned by this test.
        let dir = fixture("window-before-watcher");
        open_and_close_cleanly(&dir);
        let old = window_of(&dir);
        std::thread::sleep(Duration::from_millis(30));
        let registered: Arc<Mutex<Option<i64>>> = Arc::default();
        let at = Arc::clone(&registered);
        let state = state_with(OpenHooks {
            on_stage: Some(Arc::new(move |stage| {
                if stage == Stage::WatcherRegistered {
                    *at.lock().expect("at") = Some(serat_index::rebuild::now_ms());
                    std::thread::sleep(Duration::from_millis(200));
                }
            })),
            on_walk_start: None,
            ..OpenHooks::default()
        });
        state.open_vault(open_args(&dir)).expect("open");
        wait_until("the catch-up to record its window", || {
            window_of(&dir) > old
        });
        let window = window_of(&dir);
        let registered = registered.lock().expect("at").expect("stage seen");
        assert!(
            window <= registered,
            "window {window} is after the watcher registered at {registered}"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn window_of(dir: &Path) -> i64 {
        rusqlite::Connection::open(dir.join(".serat").join("index.db"))
            .and_then(|c| {
                c.query_row(
                    "SELECT caught_up_from_ms FROM index_meta WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap_or(0)
    }

    #[test]
    fn the_tree_walk_waits_for_the_watcher() {
        // Architecture 3.4: the watcher is registered before the walk starts. The stage
        // hook holds `WatcherRegistered` back; the walk's start must follow it.
        let dir = fixture("watcher-before-walk");
        open_and_close_cleanly(&dir);
        let log: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let (staged, started) = (Arc::clone(&log), Arc::clone(&log));
        let state = state_with(OpenHooks {
            on_stage: Some(Arc::new(move |stage| {
                if stage == Stage::WatcherRegistered {
                    std::thread::sleep(Duration::from_millis(400));
                    staged.lock().expect("log").push("watcher");
                }
            })),
            on_walk_start: Some(Arc::new(move |_| {
                started.lock().expect("log").push("walk");
            })),
            ..OpenHooks::default()
        });
        state.open_vault(open_args(&dir)).expect("open");
        wait_until("the walk to start", || {
            log.lock().expect("log").contains(&"walk")
        });
        assert_eq!(*log.lock().expect("log"), ["watcher", "walk"]);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopening_the_same_root_shuts_the_first_open_down_before_the_second_starts() {
        struct Probe(SeratIndexOpen, Arc<Mutex<Option<i64>>>);
        impl IndexOpen for Probe {
            fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
                let marker = rusqlite::Connection::open(dir.join("index.db"))
                    .and_then(|c| {
                        c.query_row("SELECT clean_close FROM index_meta WHERE id = 1", [], |r| {
                            r.get::<_, i64>(0)
                        })
                    })
                    .ok();
                *self.1.lock().expect("probe") = marker;
                self.0.open(root, dir, publish);
            }
            fn into_handle(self) -> Option<serat_index::IndexHandle> {
                self.0.into_handle()
            }
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                self.0.install_commit_observer(observer);
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                self.0.expect_folder(folder);
            }
        }
        let dir = fixture("reopen-same-root");
        let state = with_saved_editor(gateless(&dir));
        wait_ready(&state);
        let seen: Arc<Mutex<Option<i64>>> = Arc::default();
        state
            .open_vault_with(
                open_args(&dir),
                Probe(SeratIndexOpen::default(), Arc::clone(&seen)),
            )
            .expect("reopen");
        wait_ready(&state);
        assert_eq!(
            *seen.lock().expect("probe"),
            Some(1),
            "the first open had closed cleanly before the second's actor looked"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_warm_open_after_an_unclean_shutdown_compares_mtimes() {
        let dir = fixture("open-catch-up-unclean");
        {
            let state = gateless(&dir);
            wait_ready(&state);
            std::thread::sleep(Duration::from_millis(50));
            // Dropped without close_vault: the next session reads as unclean.
        }
        let before = index_hash(&dir, "10-projects/serat.md").expect("indexed");
        std::fs::write(
            dir.join("10-projects/serat.md"),
            "---\ntype: project\n---\n\n# Serat, changed while closed\n",
        )
        .expect("write");

        let state = gateless(&dir);
        wait_ready(&state);
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        wait_until("the changed note to be re-indexed", || {
            index_hash(&dir, "10-projects/serat.md").is_some_and(|hash| hash != before)
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_runtime_rebuild_replaces_the_index_and_searches_follow_the_new_handle() {
        let dir = fixture("rebuild-in-place");
        std::fs::write(dir.join("beta.md"), "# Beta\n\nzebra stripes\n").expect("fixture");
        let state = settled_state(&dir);
        let seen = collect_changed(&state);
        let zebra = |state: &AppState| {
            state.search(SearchArgs {
                query: "zebra".into(),
                offset: 0,
                limit: 10,
            })
        };
        // A search connection is open on the old file.
        assert!(matches!(
            zebra(&state).expect("search"),
            IndexRead::Ready {
                value: SearchOutcome::Hits { .. }
            }
        ));

        state.rebuild_index().expect("rebuild");
        assert!(matches!(
            state.index_status().state,
            IndexState::Ready { .. }
        ));
        match zebra(&state).expect("search") {
            IndexRead::Ready {
                value: SearchOutcome::Hits { items },
            } => assert_eq!(items[0].path, "beta.md"),
            other => panic!("the search did not follow the new handle: {other:?}"),
        }
        assert!(
            !seen.lock().expect("seen").is_empty(),
            "views are told to re-query"
        );

        // And the rebuilt handle takes saves and closes cleanly.
        let read = state
            .read_file(ReadFileArgs {
                path: "beta.md".into(),
            })
            .expect("read");
        let before = state.save_path_outcomes();
        state
            .write_file(WriteFileArgs {
                path: "beta.md".into(),
                text: "# Beta\n\nquagga\n".into(),
                base_hash: Some(read.hash),
            })
            .expect("write");
        assert_eq!(state.save_path_outcomes().submitted, before.submitted + 1);
        state.close_vault();
        let handle = serat_index::IndexHandle::open(&dir.join(".serat")).expect("reopen");
        assert!(!handle.opened_after_unclean_shutdown());
        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rebuild_with_no_vault_or_no_index_is_refused_by_name() {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        assert!(matches!(
            state.rebuild_index(),
            Err(IpcError::VaultNotFound { .. })
        ));
    }

    /// Task #389: a rebuild that cannot have the file gives up with the index it had,
    /// and one that was started for damage leaves the next open to check again. This
    /// waits the whole 10 s.
    #[test]
    fn a_rebuild_that_meets_a_reader_goes_back_to_ready() {
        let (state, dir) = quiet_state("rebuild-meets-reader");
        let index_dir = index_dir_for(&std::fs::canonicalize(&dir).expect("root"));
        let held = serat_index::Reader::open(&serat_index::index_path(&index_dir)).expect("reader");

        let parts = state.rebuild_parts().expect("open");
        let error = rebuild_open_index(&parts, RebuildReason::Corrupt, None).expect_err("held");
        assert!(
            format!("{error:?}").contains("still being read"),
            "{error:?}"
        );
        assert!(matches!(
            parts.publisher.status().state,
            IndexState::Ready { .. }
        ));
        assert!(
            !backlink_sources(&state, "other.md")
                .iter()
                .any(|p| p == "x")
        );
        drop((held, parts));

        state.close_vault();
        let handle = serat_index::IndexHandle::open(&index_dir).expect("reopen");
        assert!(handle.opened_after_unclean_shutdown(), "marked clean");
    }

    /// Task #389: the switcher's build and the extraction queue's idle pass run half a
    /// second after the last change, which is when a test, or a user, may ask for a
    /// rebuild; Windows will not remove a file they hold. A reader held here on purpose
    /// is waited for. Without the wait, Linux removes the file under it and the first
    /// assertion fails; Windows fails the rebuild.
    #[test]
    fn a_rebuild_waits_for_a_reader_before_it_removes_the_index() {
        let (state, dir) = quiet_state("rebuild-waits");
        let db =
            serat_index::index_path(&index_dir_for(&std::fs::canonicalize(&dir).expect("root")));
        let held = serat_index::Reader::open(&db).expect("reader");
        let state = Arc::new(state);
        let rebuilder = Arc::clone(&state);
        let rebuild = std::thread::spawn(move || rebuilder.rebuild_index());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!rebuild.is_finished(), "the file was not waited for");
        drop(held);
        rebuild.join().expect("join").expect("rebuild");
        state.close_vault();
    }

    /// Task #389: a program outside Serat that keeps `index.db` from being removed
    /// leaves the old index in service, with a writer that saves reach.
    #[test]
    fn a_rebuild_that_cannot_remove_the_index_goes_back_to_ready() {
        let (state, dir) = quiet_state("rebuild-cannot-remove");
        let db =
            serat_index::index_path(&index_dir_for(&std::fs::canonicalize(&dir).expect("root")));
        let held = serat_index::rebuild::hold_against_removal(&db);

        let error = state.rebuild_index().expect_err("held");
        assert!(format!("{error:?}").contains("in use"), "{error:?}");
        assert!(matches!(
            state.index_status().state,
            IndexState::Ready { .. }
        ));
        save_serat(&state, "# Serat\n\nwombatterm\n");
        wait_until("the save in the old index", || {
            search_paths(&state, "wombatterm") == ["10-projects/serat.md"]
        });

        drop(held);
        state.rebuild_index().expect("rebuild");
        state.close_vault();
    }

    /// Overwrite the root page of `links`, which `quick_check` finds and an open does not.
    fn damage_the_links_page(index_db: &Path) {
        let conn = rusqlite::Connection::open(index_db).expect("open");
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
        let root: i64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = 'links'",
                [],
                |r| r.get(0),
            )
            .expect("rootpage");
        let page: i64 = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .expect("page size");
        drop(conn);
        let mut bytes = std::fs::read(index_db).expect("read");
        let start = usize::try_from((root - 1) * page).expect("offset");
        bytes[start..start + usize::try_from(page).expect("size")].fill(0xFF);
        std::fs::write(index_db, bytes).expect("damage");
    }

    /// `index_meta.state` and `clean_close`, as a close left them.
    fn index_left(index_db: &Path) -> (String, i64) {
        rusqlite::Connection::open(index_db)
            .expect("open")
            .query_row("SELECT state, clean_close FROM index_meta", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect("meta")
    }

    type Statuses = Arc<Mutex<Vec<crate::ipc::IndexStatus>>>;

    /// [`checking_state`], with every status it sends.
    fn checking_and_logging(dir: &Path) -> (AppState, Statuses) {
        let seen = Statuses::default();
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_check_timing(Duration::from_millis(100), Duration::from_millis(100));
        let sink = Arc::clone(&seen);
        state
            .events
            .install(move |status| sink.lock().expect("seen").push(status.clone()));
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");
        (state, seen)
    }

    fn rebuilt_for(seen: &Statuses, wanted: RebuildReason) -> bool {
        seen.lock()
            .expect("seen")
            .iter()
            .any(|s| matches!(s.state, IndexState::Rebuilding { reason, .. } if reason == wanted))
    }

    /// TC-229: damage the background check finds, with the files held so that the rebuild
    /// keeps them. `behind` at once; the next opening rebuilds without running the check.
    #[test]
    fn damage_the_check_finds_in_an_index_that_is_kept_is_rebuilt_at_the_next_open() {
        let dir = unclean_vault("check-kept");
        let index_db = dir.join(".serat").join("index.db");
        damage_the_links_page(&index_db);
        let held = serat_index::rebuild::hold_against_removal(&index_db);
        let (state, _) = checking_and_logging(&dir);
        wait_until("behind", || {
            state.index_status().behind == Some(crate::ipc::BehindCause::Other)
        });
        let status = state.index_status();
        assert!(matches!(status.state, IndexState::Ready { .. }));
        assert!(
            status.index_check_problems.is_some(),
            "not the check's find"
        );
        state.close_vault();
        assert_eq!(index_left(&index_db), ("building".to_owned(), 0));

        // Still held: the rebuild cannot be made, and *Try again* is offered.
        let (state, _) = checking_and_logging(&dir);
        wait_until("Unavailable", || {
            matches!(state.index_status().state, IndexState::Unavailable { .. })
        });
        state.close_vault();

        drop(held);
        let (state, seen) = checking_and_logging(&dir);
        wait_ready(&state);
        assert!(rebuilt_for(&seen, RebuildReason::Interrupted));
        assert_eq!(check_runs(&state), 0);
        state.close_vault();
    }

    /// TC-229: the write that has the next open rebuild fails. The check then runs, and
    /// rebuilds a file it finds damaged and leaves a sound one.
    #[test]
    fn a_damage_mark_that_is_not_written_leaves_the_next_open_to_check() {
        for damaged in [false, true] {
            let dir = fixture(if damaged {
                "mark-damaged"
            } else {
                "mark-sound"
            });
            let index_db = dir.join(".serat").join("index.db");
            let (state, _) = checking_and_logging(&dir);
            wait_ready(&state);
            let held = serat_index::rebuild::hold_against_removal(&index_db);
            {
                let guard = state.open_lock();
                let indexer = &guard.as_ref().expect("open").indexer;
                indexer.fail_next_round(serat_core::IndexError::Corrupt {
                    message: "injected".to_owned(),
                });
                indexer.owe_rescan_after_rebuild();
            }
            wait_until("behind", || {
                state.index_status().behind == Some(crate::ipc::BehindCause::Other)
            });
            state
                .open_lock()
                .as_ref()
                .expect("open")
                .index_handle
                .lock()
                .expect("slot")
                .as_ref()
                .expect("the kept handle")
                .fault_injector()
                .fail_rebuild_mark();
            state.close_vault();
            let (left, clean) = index_left(&index_db);
            assert_ne!(left, "building", "the mark was written");
            assert_eq!(clean, 0);
            drop(held);

            if damaged {
                damage_the_links_page(&index_db);
            }
            let (state, seen) = checking_and_logging(&dir);
            wait_until("the check", || check_runs(&state) == 1);
            if damaged {
                wait_until("its rebuild", || rebuilt_for(&seen, RebuildReason::Corrupt));
                wait_ready(&state);
            } else {
                wait_ready(&state);
                // Waits for the check to have let go.
                let checks = Arc::clone(&state.open_lock().as_ref().expect("open").checks);
                drop(checks.exclusive());
                assert!(!rebuilt_for(&seen, RebuildReason::Corrupt));
            }
            assert!(!rebuilt_for(&seen, RebuildReason::Interrupted));
            state.close_vault();
        }
    }

    /// Task #389: the vault closing while a damage-triggered rebuild is still trying
    /// does not mark the damaged index as cleanly closed.
    #[test]
    fn a_vault_closed_during_a_damage_rebuild_leaves_the_next_open_to_check() {
        let (state, dir) = quiet_state("retired-during-rebuild");
        let index_dir = index_dir_for(&std::fs::canonicalize(&dir).expect("root"));
        let held = serat_index::rebuild::hold_against_removal(&serat_index::index_path(&index_dir));
        let parts = state.rebuild_parts().expect("open");
        let rebuild =
            std::thread::spawn(move || rebuild_open_index(&parts, RebuildReason::Corrupt, None));
        wait_until("the rebuild to start", || {
            matches!(state.index_status().state, IndexState::Rebuilding { .. })
        });
        state.close_vault();
        assert!(!rebuild.is_finished(), "closed only after it had ended");
        rebuild.join().expect("join").expect("retired");
        drop(held);
        let handle = serat_index::IndexHandle::open(&index_dir).expect("reopen");
        assert!(handle.opened_after_unclean_shutdown(), "marked clean");
    }

    // -- switcher_query (task #18c) ---------------------------------------------------

    fn switch(state: &AppState, seq: u32, query: &str) -> crate::ipc::SwitcherResults {
        state.switcher_query(&crate::ipc::SwitcherQueryArgs {
            seq,
            query: query.into(),
            limit: 20,
        })
    }

    #[test]
    fn the_switcher_answers_from_the_tree_before_the_index_is_ready() {
        struct StillRebuilding;
        impl IndexOpen for StillRebuilding {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _: &Path, _: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 10,
                    walk_complete: false,
                });
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        let dir = fixture("switcher-tree");
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO);
        // Nothing yet: not an error, an empty tree answer.
        let before = switch(&state, 1, "serat");
        assert!(before.items.is_empty());
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                StillRebuilding,
            )
            .expect("open");
        let (send, log) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));

        let found = switch(&state, 2, "serat");
        assert_eq!(found.seq, 2);
        assert_eq!(found.corpus, crate::ipc::SwitcherCorpus::Tree);
        assert_eq!(found.items[0].path, "10-projects/serat.md");
        assert!(!found.items[0].highlight.is_empty());
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_switcher_gains_the_index_and_follows_it_and_ranks_what_was_opened() {
        let dir = fixture("switcher-index");
        std::fs::write(
            dir.join("notes.md"),
            "---\ntitle: Field Notes\naliases: [zettel]\n---\n\n# Field Notes\n\n## Quagga habits\n",
        )
        .expect("fixture");
        let state = settled_state(&dir);

        // The index snapshot arrives on the worker thread after Ready.
        wait_until("an index-backed answer", || {
            switch(&state, 1, "zettel").corpus == crate::ipc::SwitcherCorpus::Index
        });
        let alias = switch(&state, 2, "zettel");
        assert_eq!(alias.items[0].path, "notes.md");
        assert_eq!(alias.items[0].matched, crate::ipc::SwitcherMatch::Alias);
        assert_eq!(alias.items[0].title.as_deref(), Some("Field Notes"));

        // Heading mode: the text before `#` filters notes, the text after matches headings.
        let heading = switch(&state, 3, "notes#quag");
        let first = &heading.items[0];
        assert_eq!(first.path, "notes.md");
        assert_eq!(first.matched, crate::ipc::SwitcherMatch::Heading);
        assert_eq!(
            first.heading.as_ref().expect("heading").text,
            "Quagga habits"
        );

        // After a webview reload the front end's `seq` restarts at 1: that must not be
        // read as "older than the 9 before the reload" (the discard rule is Rust's
        // arrival order, not the counter).
        assert!(!switch(&state, 9, "notes").items.is_empty());
        let after_reload = switch(&state, 1, "notes");
        assert_eq!(after_reload.seq, 1);
        assert!(
            !after_reload.items.is_empty(),
            "a lower seq that arrives later is still answered"
        );

        // The corpus follows the index: a note written by another tool is found
        // within the refresh delay and the build.
        std::fs::write(dir.join("zebra-crossing.md"), "# Zebra crossing\n").expect("write");
        wait_until("the new note in the switcher", || {
            switch(&state, 100, "zebra")
                .items
                .iter()
                .any(|i| i.path == "zebra-crossing.md")
        });

        // Opening a note records frecency: it leads the empty query, and the record is
        // on disk once the vault is closed.
        let read = state
            .read_file(ReadFileArgs {
                path: "notes.md".into(),
            })
            .expect("read");
        state
            .note_opened(&NoteBufferArgs {
                path: "notes.md".into(),
                base_hash: read.hash,
            })
            .expect("opened");
        let empty = switch(&state, 200, "");
        assert_eq!(empty.items[0].path, "notes.md", "{:?}", empty.items);
        state.close_vault();
        let history = std::fs::read_to_string(dir.join(".serat/history.json")).expect("history");
        assert!(history.contains("notes.md"), "{history}");

        // And it is read back at the next open (a vault with no index state of its own
        // to lean on: the record is a sibling of index.db).
        let state = settled_state(&dir);
        wait_until("an index-backed answer", || {
            switch(&state, 300, "").corpus == crate::ipc::SwitcherCorpus::Index
        });
        assert_eq!(switch(&state, 301, "").items[0].path, "notes.md");
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- the bounded flush before close (NFR-REL-01, #63) ---------------------------

    /// `close_after_flush` as its callers run it: under `opening`.
    fn close_flush(state: &AppState, deadline: Duration) -> FlushOutcome {
        let opening = state.lock_opening();
        state.close_after_flush(&opening, deadline)
    }

    /// A settled state on `dir` whose `app://closing` events are collected.
    fn closing_state(dir: &Path) -> (Arc<AppState>, Arc<Mutex<Vec<AppClosing>>>) {
        let state = Arc::new(settled_state(dir));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        state.events.install_closing(move |event| {
            sink.lock().expect("seen").push(event.clone());
            true
        });
        open_note(&state);
        (state, seen)
    }

    /// The ack of an editor whose buffers are all saved.
    fn saved(closing: &AppClosing) -> FlushAckArgs {
        FlushAckArgs {
            vault_id: closing.vault_id.clone(),
            attempt: closing.attempt,
            saved: true,
        }
    }

    /// `state` with an editor that answers every `app://closing` with "saved", for the
    /// tests that open a second vault.
    fn with_saved_editor(state: AppState) -> Arc<AppState> {
        let state = Arc::new(state);
        let editor = Arc::downgrade(&state);
        state.events.install_closing(move |c| {
            editor.upgrade().expect("state").flush_ack(&saved(c));
            true
        });
        state
    }

    /// The editor has a note open, so a close has something to flush.
    fn open_note(state: &AppState) {
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .note_opened(&NoteBufferArgs {
                path: "10-projects/serat.md".into(),
                base_hash: read.hash,
            })
            .expect("opened");
    }

    fn patch_args(state: &AppState, text: &str) -> SavePatchArgs {
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        SavePatchArgs {
            path: "10-projects/serat.md".into(),
            base_hash: read.hash,
            patches: vec![Patch {
                from: crate::ipc::Pos { line: 0, col: 0 },
                to: crate::ipc::Pos { line: 0, col: 0 },
                insert: text.into(),
            }],
        }
    }

    #[test]
    fn a_save_after_the_closing_event_and_before_the_ack_lands_on_disk() {
        let dir = fixture("flush-save");
        let (state, seen) = closing_state(&dir);
        let args = patch_args(&state, "LAST-SECOND ");
        let closer = Arc::clone(&state);
        let closing = std::thread::spawn(move || close_flush(&closer, Duration::from_secs(10)));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        let event = seen.lock().expect("seen")[0].clone();
        assert_eq!(event.deadline_ms, 10_000);
        // The window has been asked to close; the debounced save still gets in.
        state.save_patch(&args).expect("accepted during the wait");
        state.flush_ack(&saved(&event));
        assert_eq!(closing.join().expect("close"), FlushOutcome::Acked);
        let text = std::fs::read_to_string(dir.join("10-projects/serat.md")).expect("read");
        assert!(text.starts_with("LAST-SECOND "), "{text}");
        // After the close the same save is refused, as before.
        assert!(matches!(
            state.save_patch(&args),
            Err(IpcError::VaultNotFound { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_ack_ends_the_wait_early_and_a_stale_ack_does_not() {
        let dir = fixture("flush-ack");
        let (state, seen) = closing_state(&dir);
        let closer = Arc::clone(&state);
        let started = Instant::now();
        let closing = std::thread::spawn(move || close_flush(&closer, Duration::from_secs(30)));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        let asked = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&FlushAckArgs {
            vault_id: "not-this-vault".into(),
            ..saved(&asked)
        });
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            !closing.is_finished(),
            "an ack for another vault ended the wait"
        );
        let event = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&saved(&event));
        assert_eq!(closing.join().expect("close"), FlushOutcome::Acked);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(state.vault_root().is_none(), "closed after the ack");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn close_flush_with_no_ack_times_out_at_the_deadline() {
        let dir = fixture("flush-timedout");
        let (state, seen) = closing_state(&dir);
        let started = Instant::now();
        assert_eq!(
            close_flush(&state, Duration::from_secs(2)),
            FlushOutcome::TimedOut
        );
        assert!(started.elapsed() >= Duration::from_millis(1900));
        assert_eq!(seen.lock().expect("seen").len(), 1, "one event");
        assert!(state.vault_root().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_ack_closes_at_the_deadline_and_a_second_request_does_not_restart_it() {
        let dir = fixture("flush-timeout");
        let (state, seen) = closing_state(&dir);
        let (count, destroy) = destroyer();
        let started = Instant::now();
        assert!(crate::on_close_requested(&state, destroy.clone()));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        assert!(crate::on_close_requested(&state, destroy));
        wait_count(&count, 1);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(1900), "{waited:?}");
        // No upper bound on `waited` (task #224): the close behind the destroy may take
        // 2 s of ack wait plus up to 5 s CLOSE_DEADLINE plus the drain. "The wait ended at
        // its deadline" is `close_flush_with_no_ack_times_out_at_the_deadline`; a missed
        // deadline is a hang that `wait_count`'s 60 s ceiling catches; a restarted wait is
        // caught by the one-event assertion below.
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(count.load(Ordering::SeqCst), 1, "destroyed once");
        assert_eq!(seen.lock().expect("seen").len(), 1, "one event per close");
        assert!(state.vault_root().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_a_listener_but_no_vault_open_the_close_is_immediate() {
        let dir = fixture("flush-none");
        let state = Arc::new(settled_state(&dir));
        state.close_vault();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        state.events.install_closing(move |event| {
            sink.lock().expect("seen").push(event.clone());
            true
        });
        let started = Instant::now();
        assert_eq!(
            close_flush(&state, Duration::from_secs(30)),
            FlushOutcome::Immediate
        );
        assert_eq!(
            close_flush(&state, Duration::from_secs(30)),
            FlushOutcome::Immediate
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(seen.lock().expect("seen").is_empty(), "nothing to flush");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Counts destroys.
    fn destroyer() -> (
        Arc<std::sync::atomic::AtomicUsize>,
        impl Fn() + Send + Clone + 'static,
    ) {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        (count, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
    }

    /// Wait for `want` destroys under the 60 s liveness ceiling, not `wait_until`'s 10 s:
    /// the close behind a destroy is itself bounded by the vault thread's 5 s stop plus
    /// the writer drain, and on a loaded Windows runner that exceeded 10 s once (task
    /// #224). Only a hang should fail here; the panic says how long and what was seen.
    fn wait_count(count: &Arc<std::sync::atomic::AtomicUsize>, want: usize) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            if count.load(Ordering::SeqCst) >= want {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "timed out waiting for the window destroy after {:?}: {} of {want} seen",
            started.elapsed(),
            count.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn a_sink_that_panics_does_not_wedge_the_close() {
        let dir = fixture("flush-panic");
        let state = Arc::new(settled_state(&dir));
        state.events.install_closing(|_| panic!("sink exploded"));
        open_note(&state);
        let (count, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy));
        wait_count(&count, 1);
        assert!(state.vault_root().is_none());
        // A later close (another vault, say) is not stuck behind a leaked flag.
        assert_eq!(
            close_flush(&state, Duration::from_secs(30)),
            FlushOutcome::Immediate
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_close_requests_destroy_the_window_once_and_emit_one_event() {
        let dir = fixture("flush-two");
        let (state, seen) = closing_state(&dir);
        let (count, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy.clone()));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        assert!(crate::on_close_requested(&state, destroy));
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(count.load(Ordering::SeqCst), 0, "still waiting for the ack");
        let event = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&saved(&event));
        wait_count(&count, 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(seen.lock().expect("seen").len(), 1);
        // With the vault gone a further request finds nothing to close and, the window
        // being claimed already, destroys nothing.
        let (_c, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_window_close_in_progress_holds_a_vault_switch_and_then_refuses_it() {
        let dir = fixture("flush-race-a");
        let other = fixture("flush-race-a2");
        let (state, seen) = closing_state(&dir);
        let (count, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        let switcher = Arc::clone(&state);
        let target = other.display().to_string();
        let switching =
            std::thread::spawn(move || switcher.open_vault(OpenVaultArgs { root: target }));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!switching.is_finished(), "the switch raced the close");
        assert_eq!(
            state
                .vault_root()
                .map(|r| r.ends_with(dir.file_name().unwrap())),
            Some(true)
        );
        let event = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&saved(&event));
        // The switch waited for the close, and finds under the lock that the window is
        // closing (task #468): nothing is opened behind it.
        let refused = switching.join().expect("switch");
        assert!(matches!(refused, Err(IpcError::Io { .. })), "{refused:?}");
        wait_count(&count, 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(state.vault_root(), None);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_window_close_during_a_vault_switch_is_not_dropped() {
        let dir = fixture("flush-race-b");
        let other = fixture("flush-race-b2");
        let (state, seen) = closing_state(&dir);
        let switcher = Arc::clone(&state);
        let target = other.display().to_string();
        let switching =
            std::thread::spawn(move || switcher.open_vault(OpenVaultArgs { root: target }));
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        let (count, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(count.load(Ordering::SeqCst), 0, "waits for the same close");
        let event = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&saved(&event));
        switching.join().expect("switch").expect("opened");
        wait_count(&count, 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(count.load(Ordering::SeqCst), 1, "destroyed once");
        assert!(
            state.vault_root().is_none(),
            "the close ran after the switch and closed B before the window went"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_window_close_during_a_switch_to_a_missing_root_closes_the_kept_vault_once() {
        let dir = fixture("flush-race-c");
        let (state, seen) = closing_state(&dir);
        let switcher = Arc::clone(&state);
        let target = dir.join("no-such-vault").display().to_string();
        // The switch validates B before touching A, so A stays open; hold `opening`
        // long enough for the close to queue behind it.
        let opening = state.lock_opening();
        let switching =
            std::thread::spawn(move || switcher.open_vault(OpenVaultArgs { root: target }));
        let (count, destroy) = destroyer();
        assert!(crate::on_close_requested(&state, destroy));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(count.load(Ordering::SeqCst), 0);
        drop(opening);
        assert!(switching.join().expect("switch").is_err());
        wait_until("the closing event", || {
            !seen.lock().expect("seen").is_empty()
        });
        let event = seen.lock().expect("seen")[0].clone();
        state.flush_ack(&saved(&event));
        wait_count(&count, 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(seen.lock().expect("seen").len(), 1);
        assert!(state.vault_root().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- task #90: `vault://opened` and the order it is emitted in (FR-VLT-01, FR-VLT-04) --
    //
    // These prove the order at the sink: one Vec records every event in the order the
    // Rust side handed it to its emitter. Whether the webview *receives* them in that
    // order across event names is Tauri's, and is the open question in architecture
    // "Open design questions"; nothing here claims it.

    type EventLog = Arc<Mutex<Vec<(&'static str, String)>>>;

    fn logged(log: &EventLog, kind: &str, id: &str) -> bool {
        log.lock()
            .expect("log")
            .iter()
            .any(|(k, i)| *k == kind && i == id)
    }

    /// An opener whose first act is to publish `Rebuilding`, so the actor's first
    /// status is on its way the moment its thread starts; then the real open.
    struct Announcing(SeratIndexOpen);

    impl IndexOpen for Announcing {
        fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
            publish(IndexState::Rebuilding {
                reason: RebuildReason::NoIndex,
                done: 0,
                total: 1,
                walk_complete: false,
            });
            self.0.open(root, dir, publish);
        }

        fn into_handle(self) -> Option<serat_index::IndexHandle> {
            self.0.into_handle()
        }

        fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
            self.0.install_commit_observer(observer);
        }

        fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
            self.0.expect_folder(folder);
        }
    }

    /// Every event kind with the vault id it carries, in emission order. `app://closing`
    /// is acked from inside the sink so a switch with an open note does not wait.
    fn log_all_events(state: &Arc<AppState>, log: &EventLog, with_opened: bool) {
        let l = Arc::clone(log);
        state.events.install(move |s| {
            l.lock()
                .expect("log")
                .push(("index://status", s.vault_id.clone()));
        });
        let l = Arc::clone(log);
        state.events.install_tree_status(move |s| {
            l.lock()
                .expect("log")
                .push(("tree://status", s.vault_id.clone()));
        });
        let l = Arc::clone(log);
        state.events.install_changed(move |e| {
            l.lock()
                .expect("log")
                .push(("index://changed", e.vault_id.clone()));
        });
        let l = Arc::clone(log);
        state.events.install_external(move |e| {
            let id = match e {
                crate::ipc::ExternalChange::Changed { vault_id, .. }
                | crate::ipc::ExternalChange::Deleted { vault_id, .. } => vault_id.clone(),
            };
            l.lock().expect("log").push(("note://external-change", id));
        });
        if with_opened {
            let l = Arc::clone(log);
            state.events.install_opened(move |o| {
                l.lock()
                    .expect("log")
                    .push(("vault://opened", o.vault_id.clone()));
            });
        }
        let l = Arc::clone(log);
        let acker = Arc::clone(state);
        state.events.install_closing(move |c| {
            l.lock()
                .expect("log")
                .push(("app://closing", c.vault_id.clone()));
            acker.flush_ack(&saved(c));
            true
        });
    }

    fn switch_state(
        name: &str,
        hooks: impl FnOnce(&EventLog) -> OpenHooks,
        with_opened: bool,
    ) -> (Arc<AppState>, EventLog, crate::TestDir, crate::TestDir) {
        let (a, b) = (fixture(&format!("{name}-a")), fixture(&format!("{name}-b")));
        let log: EventLog = Arc::default();
        let state = Arc::new(
            AppState::with_settings(
                Arc::new(Startup::begin()),
                Boot::default(),
                Settings::default(),
            )
            .with_walk_gate(Duration::ZERO)
            .with_open_hooks(hooks(&log)),
        );
        log_all_events(&state, &log, with_opened);
        (state, log, a, b)
    }

    fn open_dir(state: &AppState, dir: &Path) -> Result<VaultOpened, IpcError> {
        state.open_vault_with(
            OpenVaultArgs {
                root: dir.display().to_string(),
            },
            Announcing(SeratIndexOpen::default()),
        )
    }

    /// Hooks that, for the vault "v2" only, hold the open thread right after the given
    /// spawn until the actor's first `index://status` for "v2" is in the log. Then the
    /// race the ordering test needs is not a race: an emit placed after that spawn
    /// loses every time, because the status is already logged when the emit comes.
    fn hold_until_first_status(log: &EventLog) -> OpenHooks {
        let hold = |log: &EventLog| -> SpawnHook {
            let log = Arc::clone(log);
            Arc::new(move |id: &str| {
                if id == "v2" {
                    wait_until("the actor's first status for v2", || {
                        logged(&log, "index://status", "v2")
                    });
                }
            })
        };
        OpenHooks {
            after_index_spawn: Some(hold(log)),
            after_vault_spawn: Some(hold(log)),
            ..OpenHooks::default()
        }
    }

    // Mutation check, run by hand on this commit (each moves the one `emit_opened`
    // call in `open_vault_with`):
    //   after Publisher::new ........... passes: equivalent, nothing can carry the id yet
    //   after Switcher::new ............ passes: equivalent, same reason
    //   after IndexActor::spawn ........ FAILS every time (hold hook: the actor's first
    //                                    status is logged before the emit comes)
    //   after VaultThread::spawn_with .. FAILS every time (same)
    //   after the `replace` ............ FAILS
    // `tree://status` is deliberately absent from the required kinds: it is emitted only
    // when the tree stream gives up after MAX_RESTARTS poisoned sessions, which no seam
    // reaches here. Its id comes from the same mint and its closure is built after the
    // emit, so the emit-point argument covers it; it is not proven by this test.
    #[test]
    fn vault_opened_precedes_every_event_carrying_the_new_id_and_the_old_id_never_follows_it() {
        let (state, log, a, b) = switch_state("opened-order", hold_until_first_status, true);
        let first = open_dir(&state, &a).expect("open A");
        wait_ready(&state);
        open_note(&state);
        let a_id = first.vault_id;
        // Switch with a note open so A's app://closing is emitted too.
        let second = open_dir(&state, &b).expect("open B");
        let b_id = second.vault_id;
        assert_ne!(a_id, b_id);
        wait_ready(&state);
        let (send, tree) = collecting_sender();
        state.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&tree));
        std::fs::write(b.join("external.md"), "# other tool\n").expect("write");
        wait_for_row(&b, "external.md");
        // The row being in the index is not the event being logged: `index://changed`
        // is emitted from the change signal's own thread, throttled, after the commit
        // (task #122: sampling the log here failed once in ten loaded runs with "no
        // index://changed for B"). Wait on the event itself, bounded, before sampling;
        // the negative assertions below still read the whole log.
        wait_until("index://changed for B", || {
            logged(&log, "index://changed", &b_id)
        });
        open_note(&state);
        close_flush(&state, Duration::from_secs(10));

        let log = log.lock().expect("log").clone();
        let opened_b = log
            .iter()
            .position(|e| *e == ("vault://opened", b_id.clone()))
            .expect("vault://opened for B");
        for (i, (kind, id)) in log.iter().enumerate() {
            // (a) nothing carrying B's id precedes its announcement.
            if *id == b_id && *kind != "vault://opened" {
                assert!(
                    i > opened_b,
                    "{kind} for B at {i} precedes opened at {opened_b}: {log:?}"
                );
            }
            // (d) the old id is dead once the new vault has been announced.
            if i > opened_b {
                assert_ne!(*id, a_id, "{kind} carries the old id after opened: {log:?}");
            }
        }
        for kind in ["index://status", "index://changed", "app://closing"] {
            assert!(
                log.iter().any(|(k, id)| *k == kind && *id == b_id),
                "no {kind} for B in the run, so the ordering of it was not tested: {log:?}"
            );
        }
        assert!(
            log.iter()
                .any(|(k, id)| *k == "app://closing" && *id == a_id),
            "A's closing event is part of the run: {log:?}"
        );
        assert_eq!(
            log.iter().filter(|(k, _)| *k == "vault://opened").count(),
            2
        );
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    // Task #151. `choose_vault_with` is `open_vault` behind a picker, so the ordering this pins
    // is the existing switch's (see the #90/#103 tests above); no separate mutant was run.
    #[test]
    fn choose_vault_switches_through_the_same_path_closing_the_old_vault_first() {
        let (state, log, a, b) = switch_state("choose-vault", |_| OpenHooks::default(), true);
        let first = open_dir(&state, &a).expect("open A");
        wait_ready(&state);
        open_note(&state);
        let a_id = first.vault_id;

        let b_root = b.clone();
        let opened = state
            .choose_vault_with(move || Some(b_root))
            .expect("the switch")
            .expect("a chosen folder is opened");
        assert_ne!(opened.vault_id, a_id);
        assert_eq!(state.vault_id().as_deref(), Some(opened.vault_id.as_str()));

        let log = log.lock().expect("log").clone();
        let closing_a = log
            .iter()
            .position(|e| *e == ("app://closing", a_id.clone()))
            .expect("A's flush");
        let opened_b = log
            .iter()
            .position(|e| *e == ("vault://opened", opened.vault_id.clone()))
            .expect("vault://opened for B");
        assert!(closing_a < opened_b, "{log:?}");
        state.close_vault();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_cancelled_choose_vault_changes_nothing() {
        let (state, log, a, b) = switch_state("choose-cancel", |_| OpenHooks::default(), true);
        let first = open_dir(&state, &a).expect("open A");
        wait_ready(&state);
        let before = log.lock().expect("log").len();
        assert!(
            state
                .choose_vault_with(|| None)
                .expect("no error")
                .is_none()
        );
        assert_eq!(state.vault_id().as_deref(), Some(first.vault_id.as_str()));
        assert_eq!(
            log.lock()
                .expect("log")
                .iter()
                .filter(|(k, _)| *k == "vault://opened" || *k == "app://closing")
                .count(),
            1,
            "a cancel emitted a switch event ({before} events before)"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_folder_picked_after_the_exit_close_is_not_opened() {
        for how in ["closed for exit", "window destroyed"] {
            let (state, _log, a, b) = switch_state("choose-exit", |_| OpenHooks::default(), true);
            open_dir(&state, &a).expect("open A");
            // The dialog is open while the window's close runs: the pick returns afterwards.
            let closer = Arc::clone(&state);
            let b_root = b.clone();
            let opened = state
                .choose_vault_with(move || {
                    {
                        let opening = closer.lock_opening();
                        closer.close_after_flush(&opening, Duration::from_millis(50));
                        if how == "closed for exit" {
                            closer.mark_closed_for_exit();
                        } else {
                            assert!(closer.claim_window_destroy());
                        }
                    }
                    Some(b_root)
                })
                .expect("no error");
            assert!(
                opened.is_none(),
                "{how}: a vault was opened during teardown"
            );
            assert!(state.vault_id().is_none(), "{how}: a vault is open");
            let _ = std::fs::remove_dir_all(&a);
            let _ = std::fs::remove_dir_all(&b);
        }
    }

    #[test]
    fn a_chosen_folder_that_cannot_be_opened_is_an_error_and_keeps_the_open_vault() {
        let (state, _log, a, b) = switch_state("choose-bad", |_| OpenHooks::default(), true);
        let first = open_dir(&state, &a).expect("open A");
        let missing = b.join("no-such-dir");
        let err = state
            .choose_vault_with(move || Some(missing))
            .expect_err("not a vault");
        assert!(matches!(err, IpcError::VaultNotFound { .. }), "{err:?}");
        assert_eq!(state.vault_id().as_deref(), Some(first.vault_id.as_str()));
        state.close_vault();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    fn state_remembering(last_vault: Option<String>, boot: Boot) -> AppState {
        let settings = Settings {
            last_vault,
            ..Settings::default()
        };
        AppState::with_settings(Arc::new(Startup::begin()), boot, settings)
    }

    #[test]
    fn launch_reopens_a_remembered_directory_and_silently_skips_a_stale_one() {
        let dir = fixture("last-vault");
        let shown = dir.display().to_string();
        let state = state_remembering(Some(shown.clone()), Boot::default());
        assert_eq!(state.launch_last_vault(), Some(dir.clone()));

        // Gone, a file, or never set: no vault, no error.
        let gone = dir.join("moved-away");
        assert_eq!(
            state_remembering(Some(gone.display().to_string()), Boot::default())
                .launch_last_vault(),
            None
        );
        let file = dir.join("10-projects/serat.md");
        assert_eq!(
            state_remembering(Some(file.display().to_string()), Boot::default())
                .launch_last_vault(),
            None
        );
        assert_eq!(
            state_remembering(None, Boot::default()).launch_last_vault(),
            None
        );

        // `--vault` wins, and a measurement opens only what it was told to.
        let explicit = Boot {
            vault: Some(dir.clone()),
            ..Boot::default()
        };
        assert_eq!(
            state_remembering(Some(shown.clone()), explicit).launch_last_vault(),
            None
        );
        for boot in [
            Boot {
                exit_after_ready: true,
                ..Boot::default()
            },
            Boot {
                exit_after_walk: true,
                ..Boot::default()
            },
        ] {
            assert_eq!(
                state_remembering(Some(shown.clone()), boot).launch_last_vault(),
                None
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Task #464: an empty folder where the remembered vault was is not opened by itself,
    /// but is when the user picks it.
    #[test]
    fn launch_leaves_an_empty_folder_alone_and_the_users_pick_opens_it() {
        let dir = fixture("last-vault-empty");
        let mount = dir.join("mount-point");
        std::fs::create_dir(&mount).expect("empty folder");
        let shown = mount.display().to_string();
        let state = with_saved_editor(state_remembering(Some(shown.clone()), Boot::default()));
        assert_eq!(state.launch_last_vault(), None);
        assert_eq!(state.lock_settings().last_vault, Some(shown.clone()));
        assert_eq!(std::fs::read_dir(&mount).expect("list").count(), 0);

        // `.serat/` alone is enough: the vault was open here before.
        std::fs::create_dir(mount.join(".serat")).expect(".serat");
        assert_eq!(state.launch_last_vault(), Some(mount.clone()));
        std::fs::remove_dir(mount.join(".serat")).expect("remove");

        let picked = mount.clone();
        let opened = state
            .choose_vault_with(move || Some(picked))
            .expect("an empty folder is a good new vault");
        assert!(opened.is_some());
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- task #464: the start screen (architecture §3.4, gap a, tests 1 to 9) -------
    //
    // The look's answer is injected: a test that runs as root can list everything.
    // Test 9, the command in the manifest, the capability and the pinned list, is in
    // `acl_manifest.rs` and `security_config.rs`.

    fn answering(look: impl Fn() -> FirstEntry + Send + Sync + 'static) -> OpenHooks {
        OpenHooks {
            look: Some(Arc::new(move |_: &Path| look())),
            ..OpenHooks::default()
        }
    }

    fn refused() -> std::io::Error {
        std::io::Error::from(std::io::ErrorKind::PermissionDenied)
    }

    type Answer = fn() -> FirstEntry;

    fn with_an_entry() -> FirstEntry {
        Ok(Some(Ok(())))
    }

    fn opened_events(state: &AppState) -> Arc<Mutex<usize>> {
        let count = Arc::new(Mutex::new(0));
        let seen = Arc::clone(&count);
        state
            .events
            .install_opened(move |_| *seen.lock().expect("count") += 1);
        count
    }

    /// (1) An error, at opening the folder or at its first entry, opens what is still a
    /// directory; (4) and `vault_left` is then absent.
    #[test]
    fn a_folder_that_answers_with_an_error_is_opened_if_it_is_a_directory() {
        let at_open: fn() -> FirstEntry = || Err(refused());
        let at_entry: fn() -> FirstEntry = || Ok(Some(Err(refused())));
        for (name, look) in [("look-open", at_open), ("look-entry", at_entry)] {
            let dir = fixture(name);
            let state = Arc::new(
                state_remembering(Some(dir.display().to_string()), Boot::default())
                    .with_open_hooks(answering(look)),
            );
            let launch = state.open_at_launch();
            assert!(launch.opened.is_some(), "{name}");
            assert_eq!(launch.vault_left, None, "{name}");
            state.close_vault();
        }
    }

    /// (2) An error and no directory, and (3) an empty folder: left, `vault_left` set,
    /// nothing written. The same for a folder that goes between the look and the open.
    #[test]
    fn a_folder_that_is_empty_or_gone_is_left_and_named() {
        let dir = fixture("look-left");
        let gone = dir.join("gone");
        let empty = dir.join("empty");
        std::fs::create_dir(&empty).expect("empty");
        let cases: [(&Path, Answer); 3] = [
            (&gone, || Err(refused())),
            (&empty, || Ok(None)),
            (&gone, with_an_entry),
        ];
        for (folder, look) in cases {
            let shown = folder.display().to_string();
            let state = Arc::new(
                state_remembering(Some(shown.clone()), Boot::default())
                    .with_open_hooks(answering(look)),
            );
            let launch = state.open_at_launch();
            assert!(launch.opened.is_none());
            assert_eq!(launch.vault_left, Some(shown.clone()));
            assert_eq!(state.vault_id(), None);
            assert_eq!(state.lock_settings().last_vault, Some(shown));
        }
        assert_eq!(std::fs::read_dir(&empty).expect("list").count(), 0);
        assert!(!gone.exists());
    }

    /// (4) `vault_left` is absent when nothing is remembered, under `--vault`, also one
    /// that fails to open, under a benchmark flag, and when the open fails otherwise.
    #[test]
    fn vault_left_is_absent_unless_the_remembered_folder_was_left() {
        let dir = fixture("look-absent");
        let shown = dir.display().to_string();
        let missing = Boot {
            vault: Some(dir.join("no-such-vault")),
            ..Boot::default()
        };
        let benchmark = Boot {
            exit_after_walk: true,
            ..Boot::default()
        };
        for (remembered, boot) in [
            (None, Boot::default()),
            (Some(shown.clone()), missing),
            (Some(shown.clone()), benchmark),
        ] {
            let state = Arc::new(
                state_remembering(remembered, boot).with_open_hooks(answering(|| Ok(None))),
            );
            let launch = state.open_at_launch();
            assert!(launch.opened.is_none());
            assert_eq!(launch.vault_left, None);
        }
        let state = Arc::new(
            state_remembering(Some(shown), Boot::default()).with_open_hooks(OpenHooks {
                fail_at: Some(FailAt::VaultThread),
                ..OpenHooks::default()
            }),
        );
        let launch = state.open_at_launch();
        assert!(launch.opened.is_none());
        assert_eq!(launch.vault_left, None);
    }

    /// (5) *Try again* on a folder still empty changes nothing; with an entry it opens,
    /// with one `vault://opened`.
    #[test]
    fn try_again_opens_the_remembered_folder_once_it_has_an_entry() {
        let dir = fixture("try-again");
        let mount = dir.join("mount-point");
        std::fs::create_dir(&mount).expect("empty");
        let state = state_remembering(Some(mount.display().to_string()), Boot::default());
        let events = opened_events(&state);

        assert!(state.open_last_vault().expect("empty").is_none());
        assert_eq!(state.vault_id(), None);
        assert_eq!(std::fs::read_dir(&mount).expect("list").count(), 0);

        std::fs::write(mount.join("a.md"), "# a\n").expect("the drive is back");
        let opened = state.open_last_vault().expect("open").expect("opened");
        assert_eq!(state.vault_id(), Some(opened.vault_id));
        assert_eq!(*events.lock().expect("count"), 1);
        state.close_vault();
    }

    /// (6) Once a vault has been announced it never switches: open, the remembered one or
    /// another, or announced with an open that then failed.
    #[test]
    fn try_again_never_switches_away_from_a_vault() {
        let (dir, other) = (fixture("no-switch-a"), fixture("no-switch-b"));
        for remembered in [&dir, &other] {
            let state = state_remembering(None, Boot::default());
            let first = state
                .open_vault(OpenVaultArgs {
                    root: dir.display().to_string(),
                })
                .expect("open");
            state.lock_settings().last_vault = Some(remembered.display().to_string());
            let events = opened_events(&state);
            let closings = Arc::new(Mutex::new(0));
            let seen = Arc::clone(&closings);
            state.events.install_closing(move |_| {
                *seen.lock().expect("count") += 1;
                true
            });
            assert!(state.open_last_vault().expect("ignored").is_none());
            assert_eq!(state.vault_id(), Some(first.vault_id));
            assert_eq!(*events.lock().expect("count"), 0);
            assert_eq!(*closings.lock().expect("count"), 0);
            state.close_vault();
        }

        let state = state_remembering(Some(dir.display().to_string()), Boot::default())
            .with_open_hooks(OpenHooks {
                fail_at: Some(FailAt::VaultThread),
                ..OpenHooks::default()
            });
        let events = opened_events(&state);
        state.open_last_vault().expect_err("the injected failure");
        assert_eq!(*events.lock().expect("count"), 1, "announced");
        assert!(state.open_last_vault().expect("ignored").is_none());
        assert_eq!(*events.lock().expect("count"), 1);
    }

    /// A hand-edited `last_vault = ""` is nothing remembered: no `vault_left` with an
    /// empty path, and nothing to try again.
    #[test]
    fn an_empty_remembered_path_is_nothing_remembered() {
        let state = Arc::new(state_remembering(Some(String::new()), Boot::default()));
        let launch = state.open_at_launch();
        assert!(launch.opened.is_none());
        assert_eq!(launch.vault_left, None);
        assert!(state.open_last_vault().expect("nothing").is_none());
    }

    /// (6) Two presses at once, each with its look done before either opens: one opens.
    #[test]
    fn two_presses_at_once_open_the_folder_once() {
        // Repeated: which press gets to the lock first is the machine's choice, and only
        // some orders show a check made before it.
        for _ in 0..20 {
            two_presses_open_once();
        }
    }

    fn two_presses_open_once() {
        let dir = fixture("two-presses");
        let both = Arc::new(std::sync::Barrier::new(2));
        let looked = Arc::clone(&both);
        let state = Arc::new(
            state_remembering(Some(dir.display().to_string()), Boot::default()).with_open_hooks(
                answering(move || {
                    looked.wait();
                    with_an_entry()
                }),
            ),
        );
        let events = opened_events(&state);
        let presses: Vec<_> = (0..2)
            .map(|_| {
                let state = Arc::clone(&state);
                std::thread::spawn(move || state.open_last_vault())
            })
            .collect();
        let opened = presses
            .into_iter()
            .map(|press| press.join().expect("pressed").expect("no error"))
            .filter(Option::is_some)
            .count();
        assert_eq!(opened, 1);
        assert_eq!(*events.lock().expect("count"), 1);
        state.close_vault();
    }

    /// (6) A press whose look is done while another folder is being opened: whether a
    /// vault has been announced is asked under `opening`, so it does not switch.
    #[test]
    fn a_press_during_another_open_does_not_switch() {
        let (dir, other) = (fixture("press-remembered"), fixture("press-other"));
        let (looking, looked) = std::sync::mpsc::channel::<()>();
        let state = Arc::new(
            state_remembering(Some(dir.display().to_string()), Boot::default()).with_open_hooks(
                answering(move || {
                    let _ = looking.send(());
                    with_an_entry()
                }),
            ),
        );
        let events = opened_events(&state);
        let opening = state.lock_opening();
        let pressing = Arc::clone(&state);
        let press = std::thread::spawn(move || pressing.open_last_vault());
        looked.recv().expect("looked");
        // The test passes without this wait. It gives a check made before the lock, which
        // is the fault looked for, the time to be made too early.
        std::thread::sleep(Duration::from_millis(200));
        let asked = state
            .ask_folder(OpenVaultArgs {
                root: other.display().to_string(),
            })
            .expect("asked");
        let picked = state
            .open_vault_guarded(&opening, asked, SeratIndexOpen::default(), false)
            .expect("the other folder");
        drop(opening);
        assert!(press.join().expect("pressed").expect("no error").is_none());
        assert_eq!(state.vault_id(), Some(picked.vault_id));
        assert_eq!(*events.lock().expect("count"), 1);
        state.close_vault();
    }

    /// (7) and (8): a look that hangs does not hold up the window's close, and its answer
    /// after the close opens nothing.
    #[test]
    fn a_hanging_look_does_not_hold_up_the_close_and_opens_nothing_after_it() {
        use std::sync::mpsc::channel;
        let dir = fixture("hanging-look");
        let (reach, reached) = channel::<()>();
        let (release, released) = channel::<()>();
        let released = Mutex::new(released);
        let state = Arc::new(
            state_remembering(Some(dir.display().to_string()), Boot::default()).with_open_hooks(
                answering(move || {
                    reach.send(()).expect("waiting");
                    let _ = released.lock().expect("released").recv();
                    with_an_entry()
                }),
            ),
        );
        let trying = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || state.open_last_vault())
        };
        reached
            .recv_timeout(Duration::from_secs(60))
            .expect("the look is asked");
        let (done, closed) = channel();
        let closing = Arc::clone(&state);
        std::thread::spawn(move || {
            let _opening = closing.lock_opening();
            closing.mark_closed_for_exit();
            let _ = done.send(());
        });
        closed
            .recv_timeout(Duration::from_secs(30))
            .expect("the close is not held up");
        release.send(()).expect("release");
        assert!(trying.join().expect("join").expect("ignored").is_none());
        assert_eq!(state.vault_id(), None);
    }

    #[test]
    fn every_successful_open_remembers_the_vault_but_a_benchmark_does_not() {
        let (a, b) = (fixture("remember-a"), fixture("remember-b"));
        let state = with_saved_editor(state_remembering(None, Boot::default()));
        let opened = state
            .open_vault(OpenVaultArgs {
                root: a.display().to_string(),
            })
            .expect("open A");
        assert_eq!(state.lock_settings().last_vault, Some(opened.root));
        let second = state
            .choose_vault_with({
                let b = b.clone();
                move || Some(b)
            })
            .expect("switch")
            .expect("opened");
        assert_eq!(state.lock_settings().last_vault, Some(second.root));
        // A refused open leaves it alone.
        let _ = state.open_vault(OpenVaultArgs {
            root: a.join("nope").display().to_string(),
        });
        assert_eq!(
            state.lock_settings().last_vault.as_deref(),
            Some(second_root_of(&state).as_str())
        );
        state.close_vault();

        let measuring = state_remembering(
            None,
            Boot {
                exit_after_ready: true,
                ..Boot::default()
            },
        );
        measuring
            .open_vault(OpenVaultArgs {
                root: a.display().to_string(),
            })
            .expect("open");
        assert_eq!(measuring.lock_settings().last_vault, None);
        measuring.close_vault();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    fn second_root_of(state: &AppState) -> String {
        state.vault_root().expect("open").display().to_string()
    }

    #[test]
    fn a_failed_open_after_vault_opened_retires_everything_that_could_carry_the_id() {
        // One run per `?` after the announcement (task #90, review B1).
        for at in [FailAt::Switcher, FailAt::IndexActor, FailAt::VaultThread] {
            let probe: PublisherProbe = Arc::default();
            let hooked = Arc::clone(&probe);
            let (state, log, a, _b) = switch_state(
                &format!("opened-fails-{at:?}"),
                move |_| OpenHooks {
                    fail_at: Some(at),
                    publisher_probe: Some(hooked),
                    ..OpenHooks::default()
                },
                true,
            );
            let err = open_dir(&state, &a).expect_err("the open fails after the emit");
            assert!(matches!(err, IpcError::Io { .. }), "{at:?}: {err:?}");
            assert!(state.vault_root().is_none(), "{at:?}: no vault is open");
            assert_eq!(
                state.index_status().vault_id,
                "",
                "{at:?}: no vault reports"
            );
            let announced = log
                .lock()
                .expect("log")
                .iter()
                .find(|(k, _)| *k == "vault://opened")
                .map(|(_, id)| id.clone())
                .expect("the announcement was made");

            // Positive, not timing: the publisher is retired, and a publish on it now
            // reaches nobody. The actor was joined before `open_vault_with` returned, so
            // nothing is mid-emit either.
            let publisher = probe.lock().expect("probe").clone();
            let publisher = publisher.unwrap_or_else(|| panic!("{at:?}: a publisher existed"));
            assert!(publisher.is_retired(), "{at:?}");
            let before = log.lock().expect("log").len();
            assert!(!publisher.publish(IndexState::Ready { note_count: 1 }));
            publisher.re_emit();
            assert_eq!(log.lock().expect("log").len(), before, "{at:?}");
            assert!(
                log.lock()
                    .expect("log")
                    .iter()
                    .skip_while(|(k, _)| *k != "vault://opened")
                    .skip(1)
                    .all(|(k, id)| *id != announced || *k == "index://status"),
                "{at:?}: only the actor's own status may fall in the window before Err"
            );

            // Only that a failed attempt does not wedge a later open of the same root.
            // It does not prove the join: the fixture is tiny, so the actor is finished
            // long before this runs. `a_failed_open_waits_for_the_index_thread...` pins it.
            let retry = AppState::with_settings(
                Arc::new(Startup::begin()),
                Boot::default(),
                Settings::default(),
            )
            .with_walk_gate(Duration::ZERO);
            let ok = open_dir(&retry, &a).expect("a re-open works");
            wait_ready(&retry);
            assert_eq!(retry.index_status().vault_id, ok.vault_id);
            retry.close_vault();
            let _ = std::fs::remove_dir_all(&a);
        }
    }

    #[test]
    fn a_failed_open_waits_for_the_index_thread_before_returning_err() {
        // SF-1 / task #90: the guard retires the publisher and then joins the actor
        // (bounded by CLOSE_DEADLINE). Removing the join makes `finished` false here.
        struct Sleeper(Arc<std::sync::atomic::AtomicBool>);
        impl IndexOpen for Sleeper {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
                let _ = folder;
            }

            fn open(&mut self, _r: &Path, _d: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Opening { reason: None });
                std::thread::sleep(Duration::from_millis(400));
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (state, _log, a, _b) = switch_state(
            "opened-join",
            |_| OpenHooks {
                fail_at: Some(FailAt::VaultThread),
                ..OpenHooks::default()
            },
            true,
        );
        let started = Instant::now();
        let err = state
            .open_vault_with(
                OpenVaultArgs {
                    root: a.display().to_string(),
                },
                Sleeper(Arc::clone(&finished)),
            )
            .expect_err("fails at the vault thread");
        assert!(matches!(err, IpcError::Io { .. }), "{err:?}");
        assert!(
            finished.load(std::sync::atomic::Ordering::SeqCst),
            "open_vault_with returned Err while the index thread was still running"
        );
        assert!(started.elapsed() < CLOSE_DEADLINE, "bounded, not unbounded");
        let _ = std::fs::remove_dir_all(&a);
    }

    // -- task #96: one index writer per index.db (ADR-0001) -------------------------
    //
    // Mutant, run by hand on this commit: `OpenHooks::skip_registry_check = true` on the
    // re-opening state makes both tests below fail (`max_running == 2`).

    /// An opener that holds the "index" for `hold`, counting how many are inside `open`
    /// at once. It stands for an actor in a long rebuild.
    #[derive(Clone)]
    struct Counting {
        running: Arc<std::sync::atomic::AtomicUsize>,
        max: Arc<std::sync::atomic::AtomicUsize>,
        hold: Duration,
        rebuild: bool,
    }

    impl IndexOpen for Counting {
        fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
            let _ = observer;
        }

        fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
            let _ = folder;
        }

        fn open(&mut self, _r: &Path, _d: &Path, publish: &dyn Fn(IndexState)) {
            use std::sync::atomic::Ordering::SeqCst;
            let now = self.running.fetch_add(1, SeqCst) + 1;
            self.max.fetch_max(now, SeqCst);
            if self.rebuild {
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 1,
                    walk_complete: false,
                });
            }
            std::thread::sleep(self.hold);
            // Released before the terminal word: the exit flag fires after this.
            self.running.fetch_sub(1, SeqCst);
            publish(IndexState::Ready { note_count: 1 });
        }
    }

    fn counting(hold_ms: u64) -> Counting {
        Counting {
            running: Arc::default(),
            max: Arc::default(),
            hold: Duration::from_millis(hold_ms),
            rebuild: true,
        }
    }

    fn plain_state(deadline: Duration) -> AppState {
        AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_actor_deadline(deadline)
    }

    fn reopen_after_detach(
        first: &AppState,
        reopen_hooks: OpenHooks,
        slow: &Counting,
        dir: &Path,
    ) -> AppState {
        let second = plain_state(Duration::from_secs(5))
            .with_detached(first.detached_writers())
            .with_open_hooks(reopen_hooks);
        assert_eq!(
            first.detached_writers().live_count(),
            1,
            "one actor detached"
        );
        let fast = Counting {
            hold: Duration::ZERO,
            ..slow.clone()
        };
        let opened = second
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                fast,
            )
            .expect("the re-open succeeds");
        assert_eq!(
            opened.index,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "no actor yet: it must wait, and say why"
        );
        // While deferred the polled status carries the same reason (task #117).
        assert_eq!(
            second.index_status().state,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "the 700 ms blocker is still running"
        );
        wait_ready(&second);
        // Ready carries no reason; and a plain open never gets one.
        assert!(matches!(
            second.index_status().state,
            IndexState::Ready { .. }
        ));
        assert_eq!(
            slow.max.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "two writers on one index.db at once"
        );
        assert_eq!(first.detached_writers().live_count(), 0);
        second
    }

    #[test]
    fn a_reopen_waits_for_an_actor_detached_by_a_failed_open() {
        let dir = fixture("detached-failed");
        let slow = counting(700);
        let first = plain_state(Duration::from_millis(100)).with_open_hooks(OpenHooks {
            fail_at: Some(FailAt::VaultThread),
            ..OpenHooks::default()
        });
        let err = first
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                slow.clone(),
            )
            .expect_err("fails after the actor spawned");
        assert!(matches!(err, IpcError::Io { .. }), "{err:?}");
        let second = reopen_after_detach(&first, OpenHooks::default(), &slow, &dir);
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reopen_waits_for_an_actor_still_running_when_the_vault_closed() {
        let dir = fixture("detached-closed");
        let slow = counting(700);
        let first = plain_state(Duration::from_secs(5));
        first
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                slow.clone(),
            )
            .expect("open");
        // The close does not wait for the actor (it never did): it must record it.
        first.close_vault();
        let second = reopen_after_detach(&first, OpenHooks::default(), &slow, &dir);
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_deferred_reopen_still_runs_the_open_catch_up_after_the_settle_bound() {
        // Review B1: the settle clock must start when the actor exists, not when the
        // open starts. Here the detached actor holds for 1.5 s and the bound is 500 ms;
        // on the previous logic the claims gave up at 500 ms, before the deferred actor
        // had even been spawned, and no walk ran.
        let dir = fixture("detached-catch-up");
        let slow = counting(1500);
        let first = plain_state(Duration::from_secs(5));
        first
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                slow.clone(),
            )
            .expect("open");
        first.close_vault();
        assert_eq!(first.detached_writers().live_count(), 1);

        let walks: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let recorded = Arc::clone(&walks);
        let second = plain_state(Duration::from_secs(5))
            .with_detached(first.detached_writers())
            .with_settle_bound(Duration::from_millis(500))
            .with_open_hooks(OpenHooks {
                on_walk_start: Some(Arc::new(move |who| {
                    recorded.lock().expect("walks").push(who);
                })),
                ..OpenHooks::default()
            });
        let fast = Counting {
            hold: Duration::ZERO,
            rebuild: false,
            ..slow
        };
        let opened = second
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                fast,
            )
            .expect("re-open");
        assert_eq!(
            opened.index,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "a deferred open says why (task #117)"
        );
        wait_ready(&second);
        wait_until("the catch-up walk", || {
            !walks.lock().expect("walks").is_empty()
        });
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A state that closed a vault whose actor (holding `hold_ms`) is still running, and
    /// a second state on the same registry with a short settle bound.
    fn detached_pair(
        name: &str,
        hold_ms: u64,
        bound_ms: u64,
    ) -> (AppState, AppState, crate::TestDir, Counting) {
        let dir = fixture(name);
        let slow = counting(hold_ms);
        let first = plain_state(Duration::from_secs(5));
        first
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                slow.clone(),
            )
            .expect("open");
        first.close_vault();
        assert_eq!(first.detached_writers().live_count(), 1);
        let second = plain_state(Duration::from_secs(5))
            .with_detached(first.detached_writers())
            .with_settle_bound(Duration::from_millis(bound_ms));
        (first, second, dir, slow)
    }

    #[test]
    fn a_deferred_reopen_populates_the_tree_without_waiting_for_the_detached_actor() {
        // Review B1 (round 2): the tree's claim must not sit behind an actor that does
        // not exist yet. The detached actor holds 2.5 s; the tree must settle well
        // inside FR-VLT-01's 2 s while it is still live, and the catch-up it was
        // refused is owed as a rescan, which runs once the real actor is up.
        let (first, second, dir, _slow) = detached_pair("detached-tree", 2500, 30_000);
        let started = Instant::now();
        let opened = second
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                SeratIndexOpen::default(),
            )
            .expect("re-open");
        assert_eq!(
            opened.index,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "a deferred open says why (task #117)"
        );
        let (send, log) = collecting_sender();
        second.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "the tree waited {:?} for the detached actor",
            started.elapsed()
        );
        assert_eq!(
            first.detached_writers().live_count(),
            1,
            "the detached actor must still be live when the tree settled"
        );
        assert!(
            second.rescan_owed(),
            "the refused catch-up is owed as a rescan"
        );
        wait_ready(&second);
        wait_until("the owed rescan to run", || !second.rescan_owed());
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_catch_up_that_never_settles_owes_a_rescan() {
        // Review S1: pins `on_unsettled` -> `Indexer::owe_rescan`. The deferred actor
        // starts but publishes nothing for 1.5 s; the bound is 100 ms. Removing the
        // `on_unsettled` wiring in `open_vault_with`, or making `owe_rescan` a no-op,
        // leaves the flag false and fails this test (both mutants run by hand).
        let (_first, second, dir, slow) = detached_pair("detached-unsettled", 400, 100);
        let silent = Counting {
            hold: Duration::from_millis(1500),
            rebuild: false,
            ..slow
        };
        second
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                silent,
            )
            .expect("re-open");
        wait_until("the unsettled claim to owe a rescan", || {
            second.rescan_owed()
        });
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_deferred_spawn_leaves_the_index_unavailable_not_opening_forever() {
        let (_first, second, dir, _slow) = detached_pair("detached-spawn-fails", 300, 30_000);
        let second = second.with_open_hooks(OpenHooks {
            fail_deferred_spawn: true,
            ..OpenHooks::default()
        });
        let opened = second
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                SeratIndexOpen::default(),
            )
            .expect("the vault opens without an actor");
        assert_eq!(
            opened.index,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "a deferred open says why (task #117)"
        );
        wait_until("Unavailable", || {
            matches!(second.index_status().state, IndexState::Unavailable { .. })
        });
        let IndexState::Unavailable { message, path } = second.index_status().state else {
            unreachable!()
        };
        assert!(
            message.contains("could not start the index thread"),
            "{message}"
        );
        assert!(path.contains(".serat"), "{path}");
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_deferred_reopen_indexes_what_changed_while_the_vault_was_closed() {
        // Review SF-2: the effect of the owed rescan, not only that the flag was taken.
        // A valid index exists (a real open and close), a `Counting` session is detached,
        // `new.md` appears while closed, and the deferred re-open indexes it.
        let dir = fixture("detached-effect");
        let real = plain_state(Duration::from_secs(5));
        open_dir_real(&real, &dir);
        wait_ready(&real);
        real.close_vault();
        let slow = counting(1500);
        let detacher = plain_state(Duration::from_secs(5));
        detacher
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                slow,
            )
            .expect("open");
        detacher.close_vault();
        assert_eq!(detacher.detached_writers().live_count(), 1);
        std::fs::write(dir.join("new.md"), "# written while closed\n").expect("write");

        let second = plain_state(Duration::from_secs(5)).with_detached(detacher.detached_writers());
        let opened = open_dir_real(&second, &dir);
        assert_eq!(
            opened.index,
            IndexState::Opening {
                reason: Some(crate::ipc::OpeningReason::PreviousIndexStillClosing)
            },
            "a deferred open says why (task #117)"
        );
        // The tree's refused catch-up is owed as a rescan; the real actor runs it.
        let (send, log) = collecting_sender();
        second.open_tree(send).expect("open_tree");
        wait_until("WalkSettled", || settled(&log));
        wait_ready(&second);
        wait_for_row(&dir, "new.md");
        second.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn open_dir_real(state: &AppState, dir: &Path) -> VaultOpened {
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open")
    }

    #[test]
    fn the_boot_info_carries_the_id_the_first_index_status_reports() {
        // Mirrors lib.rs `setup`: step 2 (`state.open_vault(..)`, keeping `opened.root`
        // and `opened.vault_id`) and the `BootInfo { vault, vault_id, open, .. }` it
        // serialises. `setup` installs the `vault://opened` sink after the boot open, so
        // here none is installed either (FR-VLT-04).
        let (state, log, a, _b) = switch_state("opened-boot", |_| OpenHooks::default(), false);
        let opened = open_dir(&state, &a).expect("boot open");
        let boot = crate::ipc::BootInfo {
            vault: Some(opened.root),
            vault_id: Some(opened.vault_id),
            open: None,
            exit_after_ready: false,
            settings_problems: Vec::new(),
            vault_left: None,
            opening: None,
        };
        wait_ready(&state);
        assert_eq!(
            boot.vault_id.as_deref(),
            Some(state.index_status().vault_id.as_str())
        );
        let log = log.lock().expect("log");
        let first = log
            .iter()
            .find(|(k, _)| *k == "index://status")
            .expect("a status event");
        assert_eq!(Some(first.1.as_str()), boot.vault_id.as_deref());
        assert!(log.iter().all(|(k, _)| *k != "vault://opened"));
        drop(log);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&a);
    }

    // -- ADR-0020: announce after the commit, narrow the slot lock (task #176) ---------

    /// The vault's commit gate, for the handle now in the slot.
    fn commit_gate(state: &AppState) -> serat_index::CommitGate {
        let guard = state.open_lock();
        let open = guard.as_ref().expect("a vault is open");
        let handle = open.index_handle.lock().expect("slot");
        handle.as_ref().expect("a handle").commit_gate()
    }

    fn notifier(state: &AppState) -> Arc<crate::consumer::ChangeNotifier> {
        let guard = state.open_lock();
        Arc::clone(guard.as_ref().expect("open").indexer.notifier())
    }

    /// A state with `serat.md`, an `other.md` to link to, settled and quiet: the change
    /// signal's 100 ms interval has long passed, so no trailing edge is owed that could
    /// be mistaken for the save's.
    fn quiet_state(name: &str) -> (AppState, crate::TestDir) {
        let dir = fixture(name);
        std::fs::write(dir.join("other.md"), "# Other\n").expect("fixture");
        let state = settled_state(&dir);
        std::thread::sleep(Duration::from_millis(400));
        (state, dir)
    }

    /// With the index full (#423): the file is written and the save answers success,
    /// by either command, whether or not the writer takes the change.
    #[test]
    fn a_save_answers_for_the_file_while_the_index_writer_holds_a_batch() {
        let (state, dir) = quiet_state("save-while-held");
        let (faults, status) = {
            let guard = state.open_lock();
            let open = guard.as_ref().expect("a vault is open");
            let slot = open.index_handle.lock().expect("slot");
            let handle = slot.as_ref().expect("a handle");
            (handle.fault_injector(), handle.writer_status())
        };
        let file = || std::fs::read_to_string(dir.join("10-projects/serat.md")).expect("read");
        // SQLITE_FULL.
        let indexer = Arc::clone(&state.open_lock().as_ref().expect("open").indexer);
        let walked = indexer.walk_count();
        faults.fail_every_commit_with(13);
        save_serat(&state, "# Serat\n\nfirst\n");
        wait_until("the batch to be held", || status.holding());
        let before = state.save_path_outcomes();
        let refused = status.refused_saves();

        save_serat(&state, "# Serat\n\nby write_file\n");
        assert_eq!(file(), "# Serat\n\nby write_file\n");
        state
            .save_patch(&patch_args(&state, "by save_patch "))
            .expect("save");
        assert!(file().starts_with("by save_patch "));

        assert_eq!(status.refused_saves(), refused + 2);
        let after = state.save_path_outcomes();
        assert_eq!(after.writer_refused, before.writer_refused + 2);
        assert_eq!(after.submitted, before.submitted);
        assert_eq!(indexer.walk_count(), walked, "no walk while held");
        faults.stop_failing();
        wait_until("the batch to be stored", || !status.holding());
        // One comparison makes up for what was refused.
        wait_until("the comparison", || {
            indexer.walk_count() > walked && !indexer.rescan_owed()
        });
        assert_eq!(indexer.walk_count(), walked + 1);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn save_serat(state: &AppState, text: &str) {
        let read = state
            .read_file(ReadFileArgs {
                path: "10-projects/serat.md".into(),
            })
            .expect("read");
        state
            .write_file(WriteFileArgs {
                path: "10-projects/serat.md".into(),
                text: text.into(),
                base_hash: Some(read.hash),
            })
            .expect("write");
    }

    fn backlink_sources(state: &AppState, path: &str) -> Vec<String> {
        match state.backlinks(NotePathArgs { path: path.into() }) {
            Ok(IndexRead::Ready { value }) => value.into_iter().map(|b| b.source_path).collect(),
            other => panic!("backlinks not ready: {other:?}"),
        }
    }

    fn search_paths(state: &AppState, query: &str) -> Vec<String> {
        match state.search(SearchArgs {
            query: query.into(),
            offset: 0,
            limit: 10,
        }) {
            Ok(IndexRead::Ready {
                value: SearchOutcome::Hits { items },
            }) => items.into_iter().map(|h| h.path).collect(),
            other => panic!("search not ready: {other:?}"),
        }
    }

    // -- resolve_links and note_anchors (task #181; FR-EDT-03, NFR-CMP-01) -------------

    fn resolve(state: &AppState, source: &str, targets: &[&str]) -> Vec<LinkResolution> {
        state
            .resolve_links(&ResolveLinksArgs {
                source_path: source.into(),
                targets: targets.iter().map(|t| (*t).to_owned()).collect(),
            })
            .expect("resolve_links")
    }

    fn resolved(state: &AppState, source: &str, target: &str) -> LinkResolution {
        resolve(state, source, &[target]).remove(0)
    }

    /// The #139 corpus' shapes over one vault: an exact path, a case-folded name, a
    /// subpath, a duplicate name (shortest path wins) and a miss.
    fn link_vault(name: &str) -> (AppState, crate::TestDir) {
        let dir = fixture(name);
        std::fs::create_dir_all(dir.join("a")).expect("dir");
        std::fs::create_dir_all(dir.join("b/c")).expect("dir");
        std::fs::write(
            dir.join("Target.md"),
            "# Target\n\n## Sub Heading\n\ntext ^blk1\n",
        )
        .expect("fixture");
        std::fs::write(dir.join("a/Dup.md"), "# Dup near\n").expect("fixture");
        std::fs::write(dir.join("b/c/Dup.md"), "# Dup far\n").expect("fixture");
        std::fs::write(dir.join("Ünï.md"), "# Unicode\n").expect("fixture");
        std::fs::create_dir_all(dir.join("é")).expect("dir");
        std::fs::create_dir_all(dir.join("ab")).expect("dir");
        std::fs::write(dir.join("é/x.md"), "# X multibyte\n").expect("fixture");
        std::fs::write(dir.join("ab/x.md"), "# X ascii\n").expect("fixture");
        let state = state(&dir);
        wait_ready(&state);
        (state, dir)
    }

    // Mutants, each run by hand and red: folding ASCII only (`to_ascii_lowercase` for
    // `fold_case` in `reads::resolve_links`) fails the `ÜNÏ` case; ordering the choice by
    // path instead of length first fails the duplicate-name case.
    #[test]
    fn resolve_links_answers_the_139_corpus_shapes_from_the_index() {
        let (state, dir) = link_vault("resolve-corpus");
        let all = resolve(
            &state,
            "Target.md",
            &[
                "Target",
                "target",
                "TARGET.md",
                "a/dup",
                "Dup",
                "ÜNÏ",
                "nothing-here",
                "Target#Sub Heading",
                "Target#sub heading",
                "Target#Nope",
                "Target#^blk1",
                "Target^blk1",
                "Target#^zzz",
                "#Sub Heading",
                "#^blk1",
            ],
        );
        let got: Vec<(&str, Option<&str>, Option<bool>)> = all
            .iter()
            .map(|r| (r.target.as_str(), r.path.as_deref(), r.subpath_found))
            .collect();
        assert_eq!(
            got,
            [
                ("Target", Some("Target.md"), None),
                ("target", Some("Target.md"), None),
                ("TARGET.md", Some("Target.md"), None),
                ("a/dup", Some("a/Dup.md"), None),
                ("Dup", Some("a/Dup.md"), None),
                ("ÜNÏ", Some("Ünï.md"), None),
                ("nothing-here", None, None),
                ("Target#Sub Heading", Some("Target.md"), Some(true)),
                ("Target#sub heading", Some("Target.md"), Some(true)),
                ("Target#Nope", Some("Target.md"), Some(false)),
                ("Target#^blk1", Some("Target.md"), Some(true)),
                ("Target^blk1", Some("Target.md"), Some(true)),
                ("Target#^zzz", Some("Target.md"), Some(false)),
                ("#Sub Heading", Some("Target.md"), Some(true)),
                ("#^blk1", Some("Target.md"), Some(true)),
            ]
        );
        assert!(all.iter().all(|r| r.via == SwitcherCorpus::Index));
        assert!(resolve(&state, "Target.md", &[]).is_empty());
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Task #184 (TC-170): the whole path, a real note through the index: `#A#B` needs B
    // under A. Mutant, run by hand and red: matching on the last segment only (the
    // pre-#184 rule) turns the "not found" rows green-to-red.
    #[test]
    fn resolve_links_requires_a_nested_subpath_to_sit_under_its_parent() {
        let dir = fixture("resolve-nested");
        std::fs::write(
            dir.join("Nest.md"),
            "# A\n\n## B\n\n# C\n\n## B\n\n### D\n\n# A\n\n## F\n\n### G\n",
        )
        .expect("fixture");
        let state = state(&dir);
        wait_ready(&state);
        let got: Vec<Option<bool>> = resolve(
            &state,
            "Nest.md",
            &[
                "Nest#A#B",
                "Nest#C#B#D",
                "Nest#A#D",
                "Nest#A#F#G",
                "Nest#B#A",
                "Nest#B",
                "#C#D",
            ],
        )
        .iter()
        .map(|r| r.subpath_found)
        .collect();
        assert_eq!(
            got,
            [
                Some(true),
                Some(true),
                Some(false),
                Some(true),
                Some(false),
                Some(true),
                Some(true)
            ]
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Re-indexing replaces the note's blocks, so a level cannot go stale: an external
    // edit of `## B` to `# B` moves `#A#B` from found to not found.
    #[test]
    fn a_reindexed_heading_level_changes_the_nested_subpath_answer() {
        let dir = fixture("resolve-nested-edit");
        std::fs::write(dir.join("Edit.md"), "# A\n\n## B\n").expect("fixture");
        let state = state(&dir);
        wait_ready(&state);
        assert_eq!(
            resolved(&state, "Edit.md", "Edit#A#B").subpath_found,
            Some(true)
        );
        std::fs::write(dir.join("Edit.md"), "# A\n\n# B\n").expect("edit");
        wait_until("the re-indexed level", || {
            resolved(&state, "Edit.md", "Edit#A#B").subpath_found == Some(false)
        });
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tree_resolver_agrees_with_the_index_on_the_same_paths() {
        let (state, dir) = link_vault("resolve-agree");
        let paths = [
            "Target.md",
            "a/Dup.md",
            "b/c/Dup.md",
            "Ünï.md",
            "é/x.md",
            "ab/x.md",
        ];
        for target in [
            "Target",
            "TARGET.md",
            "a/dup",
            "Dup",
            "ÜNÏ",
            "b/c/dup",
            "gone",
            "x",
        ] {
            let from_index = resolved(&state, "Target.md", target).path;
            let from_tree = serat_index::read::resolve_among_paths(
                paths.iter().copied(),
                &serat_core::fold_case(target),
            );
            assert_eq!(from_tree, from_index, "target {target:?}");
        }
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_links_before_ready_answers_from_the_tree_and_checks_no_subpath() {
        let answers = crate::reads::resolve_links(
            IndexState::Opening { reason: None },
            std::path::Path::new("/nonexistent-vault-root"),
            "Target.md",
            &["target#Heading".to_owned(), "gone".to_owned()],
            || {
                std::sync::Arc::new(serat_index::read::PathResolver::new([
                    "Target.md",
                    "x/Other.md",
                ]))
            },
        );
        assert_eq!(answers[0].path.as_deref(), Some("Target.md"));
        assert_eq!(answers[0].subpath_found, None);
        assert_eq!(answers[0].via, SwitcherCorpus::Tree);
        assert_eq!(answers[1].path, None);
        assert_eq!(answers[1].via, SwitcherCorpus::Tree);
    }

    #[test]
    fn resolve_links_answers_at_most_the_documented_number_of_targets() {
        let targets: Vec<String> = (0..crate::reads::MAX_LINK_TARGETS + 5)
            .map(|i| format!("n{i}"))
            .collect();
        let answers = crate::reads::resolve_links(
            IndexState::Opening { reason: None },
            std::path::Path::new("/nonexistent-vault-root"),
            "a.md",
            &targets,
            std::sync::Arc::default,
        );
        assert_eq!(answers.len(), crate::reads::MAX_LINK_TARGETS);
    }

    #[test]
    fn note_anchors_lists_headings_and_block_ids_and_refuses_what_is_not_a_note() {
        let (state, dir) = link_vault("anchors");
        let found = state
            .note_anchors(NotePathArgs {
                path: "Target.md".into(),
            })
            .expect("anchors");
        let IndexRead::Ready { value } = found else {
            panic!("expected ready, got {found:?}");
        };
        assert_eq!(value.headings, ["Target", "Sub Heading"]);
        assert_eq!(value.block_ids, ["blk1"]);
        // A note with none is an answer, not an error.
        let bare = state
            .note_anchors(NotePathArgs {
                path: "Ünï.md".into(),
            })
            .expect("anchors");
        let IndexRead::Ready { value } = bare else {
            panic!("expected ready, got {bare:?}");
        };
        assert_eq!(value.headings, ["Unicode"]);
        assert!(value.block_ids.is_empty());
        assert!(matches!(
            state.note_anchors(NotePathArgs {
                path: "missing.md".into()
            }),
            Err(IpcError::NotFound { .. })
        ));
        assert!(matches!(
            state.note_anchors(NotePathArgs {
                path: "../escape.md".into()
            }),
            Err(IpcError::PathEscapesVault { .. })
        ));
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_link_commands_with_no_vault_open_are_refused_by_name() {
        let bare = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        );
        assert!(matches!(
            bare.resolve_links(&ResolveLinksArgs {
                source_path: "a.md".into(),
                targets: vec!["b".into()],
            }),
            Err(IpcError::VaultNotFound { .. })
        ));
        assert!(matches!(
            bare.note_anchors(NotePathArgs {
                path: "a.md".into()
            }),
            Err(IpcError::VaultNotFound { .. })
        ));
    }

    #[test]
    fn the_link_commands_round_trip_the_contracts_json() {
        let args: ResolveLinksArgs =
            serde_json::from_str(r#"{"source_path":"a.md","targets":["b","c#d"]}"#).expect("args");
        assert_eq!(args.targets, ["b", "c#d"]);
        let answer = LinkResolution {
            target: "b".into(),
            path: None,
            subpath_found: None,
            via: SwitcherCorpus::Tree,
        };
        assert_eq!(
            serde_json::to_value(&answer).expect("json"),
            serde_json::json!({"target":"b","path":null,"subpath_found":null,"via":"tree"})
        );
        let anchors = IndexRead::Ready {
            value: NoteAnchors {
                headings: vec!["H".into()],
                block_ids: vec!["x".into()],
            },
        };
        let json = serde_json::to_value(&anchors).expect("json");
        assert_eq!(json["kind"], "ready");
        assert_eq!(json["value"]["block_ids"][0], "x");
    }

    // ADR-0020: a `resolve_links` made on `index://changed` for a save whose commit was
    // held sees the new link; made while the commit is held it does not. Mutant: announce
    // at the submit (`changed()` there) and the held-phase assertion fails; open the
    // reader once and cache it and the post-release assertion fails.
    #[test]
    fn a_resolve_links_made_on_index_changed_sees_the_saved_note() {
        let (state, dir) = quiet_state("resolve-after-commit");
        let seen = collect_changed(&state);
        let gate = commit_gate(&state);
        let before = resolved(&state, "10-projects/serat.md", "fresh-note");
        assert_eq!(before.path, None);

        let hold = gate.hold();
        state
            .write_file(WriteFileArgs {
                path: "fresh-note.md".into(),
                text: "# Fresh\n\n## Part\n".into(),
                base_hash: None,
            })
            .expect("create");
        assert!(
            hold.wait_reached(Duration::from_secs(10)),
            "the writer never reached the held commit"
        );
        assert_eq!(
            resolved(&state, "10-projects/serat.md", "fresh-note").path,
            None,
            "the held transaction is invisible to the resolver"
        );
        assert!(seen.lock().expect("seen").is_empty());

        drop(hold);
        wait_until("index://changed after the release", || {
            !seen.lock().expect("seen").is_empty()
        });
        let after = resolved(&state, "10-projects/serat.md", "fresh-note#Part");
        assert_eq!(after.path.as_deref(), Some("fresh-note.md"));
        assert_eq!(after.subpath_found, Some(true));
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Mutants, each run by hand on this commit and each red:
    //   1. restore `notifier().changed()` at the submit in `submit_to_index`: the
    //      generation has moved while the commit is held, so the first assertion fails
    //      every time (it does not depend on the event's throttle);
    //   2. drop `install_commit_observer` in `open_vault_guarded`: no event ever follows
    //      the release, and `wait_until` times out;
    //   3. (with 1) the event precedes the commit, so the reads below would see the old
    //      snapshot.
    #[test]
    fn index_changed_follows_the_saves_commit_and_a_read_on_it_sees_the_save() {
        let (state, dir) = quiet_state("announce-after-commit");
        let seen = collect_changed(&state);
        let notifier = notifier(&state);
        let generation = notifier.generation();
        let gate = commit_gate(&state);
        assert!(backlink_sources(&state, "other.md").is_empty());

        let hold = gate.hold();
        save_serat(
            &state,
            "---\ntype: project\n---\n\n# Serat\n\nSee [[other]] and quokkaterm.\n",
        );
        assert!(
            hold.wait_reached(Duration::from_secs(10)),
            "the writer never reached the held commit"
        );
        // The save was submitted (the command has returned) and the transaction is open:
        // nothing may have been announced, and the generation has not moved.
        assert_eq!(
            notifier.generation(),
            generation,
            "a change was announced before the commit"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            seen.lock().expect("seen").is_empty(),
            "index://changed was emitted while the commit was held"
        );
        assert!(
            backlink_sources(&state, "other.md").is_empty(),
            "the held transaction is invisible to a reader"
        );

        drop(hold);
        wait_until("index://changed after the release", || {
            !seen.lock().expect("seen").is_empty()
        });
        // On the event: the saved state is visible to every reader the views use.
        assert_eq!(
            backlink_sources(&state, "other.md"),
            ["10-projects/serat.md"]
        );
        assert_eq!(search_paths(&state, "quokkaterm"), ["10-projects/serat.md"]);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Mutant: hold the slot guard across `serat_index::apply` in `submit_to_index`: the
    // second save blocks on the slot mutex behind the first's load and this times out.
    #[test]
    fn a_second_save_completes_while_the_first_is_held_in_its_load() {
        let (inside_tx, inside_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let inside_tx = Mutex::new(inside_tx);
        let release_rx = Mutex::new(release_rx);
        let hook: crate::state::SaveLoadHook = Arc::new(move |path: &str| {
            if path == "10-projects/serat.md" {
                let _ = inside_tx.lock().expect("tx").send(());
                let _ = release_rx
                    .lock()
                    .expect("rx")
                    .recv_timeout(Duration::from_secs(20));
            }
        });
        let dir = fixture("narrow-slot-lock");
        std::fs::write(dir.join("second.md"), "# Second\n").expect("fixture");
        let state = Arc::new(state_with(OpenHooks {
            in_save_load: Some(hook),
            ..OpenHooks::default()
        }));
        state.open_vault(open_args(&dir)).expect("open");
        wait_ready(&state);

        let first = Arc::clone(&state);
        let first = std::thread::spawn(move || save_serat(&first, "# Serat, first\n"));
        inside_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the first save never reached its load");

        let before = state.save_path_outcomes();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let second = Arc::clone(&state);
        let second = std::thread::spawn(move || {
            let read = second
                .read_file(ReadFileArgs {
                    path: "second.md".into(),
                })
                .expect("read");
            second
                .write_file(WriteFileArgs {
                    path: "second.md".into(),
                    text: "# Second, saved\n".into(),
                    base_hash: Some(read.hash),
                })
                .expect("write");
            let _ = done_tx.send(());
        });
        let finished = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        // Release the first save whatever happened, so a red run does not hang.
        let _ = release_tx.send(());
        first.join().expect("first save");
        second.join().expect("second save");
        assert!(
            finished,
            "a save on another note waited behind the first save's load (slot lock held across the parse)"
        );
        assert_eq!(
            state.save_path_outcomes().submitted,
            before.submitted + 2,
            "both saves were submitted (the second while the first was in its load)"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A rebuilt handle announces again (the observer survives a rebuild).
    #[test]
    fn a_rebuilt_handle_still_announces_the_saves_commit() {
        let (state, dir) = quiet_state("announce-after-rebuild");
        state.rebuild_index().expect("rebuild");
        std::thread::sleep(Duration::from_millis(400));
        let seen = collect_changed(&state);
        let notifier = notifier(&state);
        let generation = notifier.generation();
        let gate = commit_gate(&state);
        let hold = gate.hold();
        save_serat(&state, "# Serat\n\nSee [[other]] and wombatterm.\n");
        assert!(hold.wait_reached(Duration::from_secs(10)));
        assert_eq!(notifier.generation(), generation);
        assert!(seen.lock().expect("seen").is_empty());
        drop(hold);
        wait_until("index://changed from the rebuilt handle's writer", || {
            !seen.lock().expect("seen").is_empty()
        });
        assert_eq!(search_paths(&state, "wombatterm"), ["10-projects/serat.md"]);
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The race the lock narrowing introduces (ADR-0020 decision 2): a save holds a clone
    // of the writer, a rebuild stops that writer, then the save submits. It is refused and
    // counted, not submitted, and the rebuild (which re-walks the disk after the writer
    // stopped) indexes the saved bytes.
    #[test]
    fn a_save_whose_writer_a_rebuild_stopped_is_refused_and_the_rebuild_indexes_it() {
        let (inside_tx, inside_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let inside_tx = Mutex::new(inside_tx);
        let release_rx = Mutex::new(release_rx);
        let hook: crate::state::SaveLoadHook = Arc::new(move |path: &str| {
            if path == "10-projects/serat.md" {
                let _ = inside_tx.lock().expect("tx").send(());
                let _ = release_rx
                    .lock()
                    .expect("rx")
                    .recv_timeout(Duration::from_secs(20));
            }
        });
        let dir = fixture("save-vs-rebuild");
        let state = Arc::new(state_with(OpenHooks {
            in_save_load: Some(hook),
            ..OpenHooks::default()
        }));
        state.open_vault(open_args(&dir)).expect("open");
        wait_ready(&state);
        // The writer the save will have cloned: it reports `WriterStopped` once stopped.
        let old_writer = {
            let guard = state.open_lock();
            let open = guard.as_ref().expect("open");
            let slot = open.index_handle.lock().expect("slot");
            slot.as_ref().expect("handle").writer()
        };
        let before = state.save_path_outcomes();

        let saver = Arc::clone(&state);
        let saver = std::thread::spawn(move || {
            save_serat(&saver, "# Serat\n\nnarwhalterm\n");
        });
        inside_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the save never reached its load");
        let rebuilder = Arc::clone(&state);
        let rebuilder = std::thread::spawn(move || rebuilder.rebuild_index());
        wait_until("the rebuild to stop the old writer", || {
            serat_core::IndexWriter::flush(&old_writer).is_err()
        });
        let _ = release_tx.send(());
        saver.join().expect("save");
        rebuilder.join().expect("rebuild").expect("rebuild result");

        let after = state.save_path_outcomes();
        assert_eq!(after.writer_refused, before.writer_refused + 1);
        assert_eq!(after.submitted, before.submitted);
        wait_ready(&state);
        assert_eq!(
            search_paths(&state, "narwhalterm"),
            ["10-projects/serat.md"]
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_external_change_is_announced_once_after_its_commit() {
        let (state, dir) = quiet_state("announce-external-once");
        let seen = collect_changed(&state);
        let notifier = notifier(&state);
        let before = notifier.generation();
        std::fs::write(dir.join("external.md"), "# By another tool\n").expect("write");
        wait_for_row(&dir, "external.md");
        wait_until("index://changed", || !seen.lock().expect("seen").is_empty());
        // Drain the writer, so every batch the reconciler submitted has committed and
        // been reported; then the count is a fact, not a wait.
        {
            let guard = state.open_lock();
            let open = guard.as_ref().expect("open");
            let slot = open.index_handle.lock().expect("slot");
            serat_core::IndexWriter::flush(&slot.as_ref().expect("handle").writer())
                .expect("flush");
        }
        assert_eq!(
            notifier.generation(),
            before + 1,
            "one commit, one announcement"
        );
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The last save's post-commit event is suppressed at close: the notifier is closed
    // before the handle, so the observer still runs (the generation moves) and emits
    // nothing (ADR-0020 decision 3, close ordering).
    #[test]
    fn the_notifier_is_closed_before_the_handle_so_the_last_saves_event_is_suppressed() {
        let (state, dir) = quiet_state("announce-close-order");
        let seen = collect_changed(&state);
        let notifier = notifier(&state);
        let generation = notifier.generation();
        let gate = commit_gate(&state);
        let hold = gate.hold();
        save_serat(&state, "# Serat, the last save\n");
        assert!(hold.wait_reached(Duration::from_secs(10)));
        let state = Arc::new(state);
        let closer = Arc::clone(&state);
        let closing = std::thread::spawn(move || closer.close_vault());
        wait_until("the notifier to be closed", || notifier.is_closed());
        drop(hold);
        closing.join().expect("close");
        assert!(
            notifier.generation() > generation,
            "the observer ran after the commit"
        );
        assert!(
            seen.lock().expect("seen").is_empty(),
            "an event was emitted after the notifier closed: {:?}",
            seen.lock()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The lock invariant (ADR-0020 decision 3, N3): nothing that runs on the writer's
    // thread in the observer path may be held by a thread waiting on the writer. With the
    // writer parked in a held commit, the notifier's mutex and the switcher's work mutex
    // are free, and nothing in the notifier or the switcher calls into the writer.
    #[test]
    fn the_announcing_path_never_waits_on_the_writer() {
        let (state, dir) = quiet_state("announce-lock-invariant");
        let notifier = notifier(&state);
        let gate = commit_gate(&state);
        let hold = gate.hold();
        save_serat(&state, "# Serat, parked\n");
        assert!(hold.wait_reached(Duration::from_secs(10)));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let probe = Arc::clone(&notifier);
        let state = Arc::new(state);
        let opened = Arc::clone(&state);
        let prober = std::thread::spawn(move || {
            let _ = probe.generation();
            opened
                .note_opened(&NoteBufferArgs {
                    path: "other.md".into(),
                    base_hash: opened
                        .read_file(ReadFileArgs {
                            path: "other.md".into(),
                        })
                        .expect("read")
                        .hash,
                })
                .expect("opened");
            let _ = tx.send(());
        });
        let free = rx.recv_timeout(Duration::from_secs(5)).is_ok();
        drop(hold);
        prober.join().expect("probe");
        assert!(
            free,
            "the notifier or the switcher was blocked behind the parked writer"
        );

        // And structurally: neither file calls a writer barrier, outside its tests. The
        // scan matches method names as text: it does not see a `close` or a join, and a
        // legitimate `BufWriter::flush` in the switcher would trip it (the safe direction).
        for file in ["src/consumer.rs", "src/switcher.rs"] {
            let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file))
                .expect("source");
            let production = text.split("#[cfg(test)]\nmod tests").next().expect("split");
            for barrier in [
                "submit_blocking",
                "close_clean",
                ".flush()",
                ".resolve_links()",
            ] {
                let calls = production
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .any(|line| line.contains(barrier));
                assert!(!calls, "{file} calls {barrier}");
            }
        }
        state.close_vault();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod hydrate_tests;
#[cfg(test)]
mod not_local_tests;
#[cfg(test)]
mod rebuild_tests;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
pub(crate) mod unread_tests;
