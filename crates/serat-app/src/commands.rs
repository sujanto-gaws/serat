//! The Tauri command surface: `contracts/ipc.rs`, and nothing else.
//!
//! Every function here is three lines and contains no decision. The rules live in
//! [`crate::state::AppState`], where they can be asserted without a running
//! application — which is the only way the boundary rules get tests that can fail.
//!
//! Two commands are not in the contract, and both are instrumentation rather than
//! product: [`mark_first_paint`] and [`mark_vault_usable`] are the two marks
//! NFR-PRF-01 is measured on (see [`crate::startup`]). They are commands because the
//! only thing that knows a frame has been composited is the webview, and the only way
//! it can say so is to call one.

use std::sync::Arc;

use tauri::State;
use tauri::ipc::Channel;

use crate::ipc::{
    AssetArgs, AssetInfo, Backlink, CreateFolderArgs, ExternalChange, FileContents, FileWritten,
    FlushAckArgs, FolderCreated, GitignoreAppended, GitignoreOffer, HydrateArgs, Hydrated,
    IndexRead, IndexStatus, IpcError, LaunchEnd, LinkResolution, MarkTreeArgs, NotLocalList,
    NotLocalListArgs, NoteAnchors, NoteBufferArgs, NotePathArgs, NoteWarnings, OpenVaultArgs,
    PaintPoints, Patch, QueryAnswer, QueryArgs, ReadAssetRangeArgs, ReadFileArgs, RebaseBufferArgs,
    RefusedName, ResolveLinksArgs, RetryIndexArgs, SavePatchArgs, SearchArgs, SearchOutcome,
    SetKeybindingArgs, SetLivePreviewArgs, SetUiThemeArgs, SwitcherQueryArgs, SwitcherResults,
    TreeMessage, TypeRegistry, UiSettings, UnreadNotesList, UnreadNotesListArgs, VaultOpened,
    WriteFileArgs,
};
use crate::offload;
use crate::startup;
use crate::state::AppState;
use crate::tree_stream::TreeSender;

/// `open_vault(args) -> Result<VaultOpened, IpcError>`
///
/// # Errors
///
/// As [`AppState::open_vault`].
// Not a granted command (the ACL test pins that). Opening closes the previous vault, which
// waits up to 2 s for the editor's flush ack (NFR-REL-01), so it runs on the blocking pool.
#[tauri::command]
pub async fn open_vault(
    state: State<'_, Arc<AppState>>,
    args: OpenVaultArgs,
) -> Result<VaultOpened, IpcError> {
    state.open_vault_off_thread(args).await
}

/// `choose_vault() -> Result<Option<VaultOpened>, IpcError>`
///
/// Shows the native folder dialog and opens the folder the user picks (task #151, US-01).
/// The webview sends no path and the dialog is not exposed to it: the plugin is called from
/// here only. `Ok(None)` is a cancelled dialog and changes nothing.
///
/// # Errors
///
/// As [`AppState::open_vault`].
#[tauri::command]
pub async fn choose_vault(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<VaultOpened>, IpcError> {
    use tauri_plugin_dialog::DialogExt as _;
    state
        .choose_vault_off_thread(move || {
            // Parented to the window, which makes it modal over it where the window manager
            // honours that (not guaranteed on Linux GTK); the real control is the
            // `closed_for_exit` guard in `choose_vault_with`, which refuses a pick that
            // returns after the exit's close. Blocks the pool thread until the user answers,
            // never the webview's.
            window
                .dialog()
                .file()
                .set_parent(&window)
                .blocking_pick_folder()
                .and_then(|picked| picked.into_path().ok())
        })
        .await
}

/// `open_last_vault() -> Result<Option<VaultOpened>, IpcError>`: *Try again* on the start
/// screen (task #464). No arguments: the path is the remembered one, never the webview's
/// (ADR-0012).
///
/// # Errors
///
/// As [`AppState::open_last_vault`].
#[tauri::command]
pub async fn open_last_vault(
    state: State<'_, Arc<AppState>>,
) -> Result<Option<VaultOpened>, IpcError> {
    state.open_last_vault_off_thread().await
}

/// `launch_result() -> Result<LaunchEnd, IpcError>`: how the open at launch ended, for a
/// page whose `BootInfo` has `opening` (task #468). Answers once it has ended, or at once
/// when another vault has overtaken it. No arguments (ADR-0012).
///
/// # Errors
///
/// Only if the wait itself failed.
#[tauri::command]
pub async fn launch_result(state: State<'_, Arc<AppState>>) -> Result<LaunchEnd, IpcError> {
    state.launch_result_off_thread().await
}

/// `read_file(args) -> Result<FileContents, IpcError>`
///
/// # Errors
///
/// As [`AppState::read_file`].
#[tauri::command]
pub async fn read_file(
    state: State<'_, Arc<AppState>>,
    args: ReadFileArgs,
) -> Result<FileContents, IpcError> {
    state.read_file_off_thread(args).await
}

/// `write_file(args) -> Result<FileWritten, IpcError>`
///
/// # Errors
///
/// As [`AppState::write_file`].
#[tauri::command]
pub async fn write_file(
    state: State<'_, Arc<AppState>>,
    args: WriteFileArgs,
) -> Result<FileWritten, IpcError> {
    state.write_file_off_thread(args).await
}

/// `index_status() -> IndexStatus`
///
/// Never blocks and never touches SQLite.
#[tauri::command]
#[must_use]
pub fn index_status(state: State<'_, Arc<AppState>>) -> IndexStatus {
    state.index_status()
}

/// `gitignore_offer_status() -> Result<GitignoreOffer, IpcError>`
///
/// # Errors
///
/// As [`AppState::gitignore_offer_status`].
#[tauri::command]
pub async fn gitignore_offer_status(
    state: State<'_, Arc<AppState>>,
) -> Result<GitignoreOffer, IpcError> {
    state.gitignore_offer_status_off_thread().await
}

/// `append_gitignore_entry() -> Result<GitignoreAppended, IpcError>`. Takes no path.
///
/// # Errors
///
/// As [`AppState::append_gitignore_entry`].
#[tauri::command]
pub async fn append_gitignore_entry(
    state: State<'_, Arc<AppState>>,
) -> Result<GitignoreAppended, IpcError> {
    state.append_gitignore_entry_off_thread().await
}

/// `decline_gitignore_offer() -> Result<(), IpcError>`
///
/// # Errors
///
/// As [`AppState::decline_gitignore_offer`].
#[tauri::command]
pub async fn decline_gitignore_offer(state: State<'_, Arc<AppState>>) -> Result<(), IpcError> {
    state.decline_gitignore_offer_off_thread().await
}

/// `get_ui_settings() -> UiSettings`
///
/// Runs on the blocking pool: the settings lock is held across the file write of a
/// concurrent `set_*` (task #133). Tauri requires an async command that borrows `State`
/// to return a `Result`; this never fails on its own.
#[tauri::command]
pub async fn get_ui_settings(state: State<'_, Arc<AppState>>) -> Result<UiSettings, IpcError> {
    state.get_ui_settings_off_thread().await
}

/// `set_live_preview(args) -> Result<(), IpcError>`
///
/// # Errors
///
/// As [`AppState::set_live_preview`].
#[tauri::command]
pub async fn set_live_preview(
    state: State<'_, Arc<AppState>>,
    args: SetLivePreviewArgs,
) -> Result<(), IpcError> {
    state.set_live_preview_off_thread(args).await
}

/// `set_ui_theme(args) -> Result<(), IpcError>`
///
/// The native window theme is set here, in Rust, so the webview needs no
/// `core:window` permission. See [`crate::apply_window_theme`].
///
/// # Errors
///
/// As [`AppState::set_ui_theme`].
#[tauri::command]
pub async fn set_ui_theme<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, Arc<AppState>>,
    args: SetUiThemeArgs,
) -> Result<(), IpcError> {
    state.set_ui_theme_off_thread(args).await?;
    // Always, also when the value did not change: it repairs a failed `set_theme`
    // or a Linux desktop override.
    state
        .apply_ui_theme_off_thread(move |theme| crate::apply_window_theme(&window, theme))
        .await
}

/// `set_keybinding(args) -> Result<(), IpcError>`
///
/// # Errors
///
/// As [`AppState::set_keybinding`].
#[tauri::command]
pub async fn set_keybinding(
    state: State<'_, Arc<AppState>>,
    args: SetKeybindingArgs,
) -> Result<(), IpcError> {
    state.set_keybinding_off_thread(args).await
}

/// `search(args) -> Result<IndexRead<SearchOutcome>, IpcError>`
///
/// Never waits for the index. The read itself runs in `spawn_blocking`: serat-index's
/// search connection has one lock (a newer search interrupts the older, which returns
/// `SearchOutcome::Superseded`, passed through unchanged), and waiting for it blocks a
/// thread, which must never be a Tauri async worker or the webview main thread.
///
/// # Errors
///
/// As [`AppState::search`]; a panicked read thread is reported as [`IpcError::Io`].
#[tauri::command]
pub async fn search(
    state: State<'_, Arc<AppState>>,
    args: SearchArgs,
) -> Result<IndexRead<SearchOutcome>, IpcError> {
    let state = Arc::clone(&state);
    offload::blocking(move || state.search(args)).await
}

/// `switcher_query(args) -> SwitcherResults`
///
/// Never fails and never waits for the index (before `Ready` it answers from the tree's
/// paths). The match runs in `spawn_blocking`, off the webview thread and off a Tauri
/// async worker: a query serialises behind the one before it, and that wait must not
/// hold either.
#[tauri::command]
pub async fn switcher_query(
    state: State<'_, Arc<AppState>>,
    args: SwitcherQueryArgs,
) -> Result<SwitcherResults, IpcError> {
    let state = Arc::clone(&state);
    offload::blocking(move || Ok(state.switcher_query(&args))).await
}

/// `backlinks(args) -> Result<IndexRead<Vec<Backlink>>, IpcError>`
///
/// # Errors
///
/// As [`AppState::backlinks`].
#[tauri::command]
pub async fn backlinks(
    state: State<'_, Arc<AppState>>,
    args: NotePathArgs,
) -> Result<IndexRead<Vec<Backlink>>, IpcError> {
    state.backlinks_off_thread(args).await
}

/// `query(args) -> Result<QueryAnswer, IpcError>`
///
/// Never waits for the index. Off the webview thread and off a Tauri async worker.
///
/// # Errors
///
/// As [`AppState::query`].
#[tauri::command]
pub async fn query(
    state: State<'_, Arc<AppState>>,
    args: QueryArgs,
) -> Result<QueryAnswer, IpcError> {
    state.query_off_thread(args).await
}

/// `resolve_links(args) -> Result<Vec<LinkResolution>, IpcError>`
///
/// Never waits for the index. Off the webview thread and off a Tauri async worker, like
/// `backlinks`.
///
/// # Errors
///
/// As [`AppState::resolve_links`].
#[tauri::command]
pub async fn resolve_links(
    state: State<'_, Arc<AppState>>,
    args: ResolveLinksArgs,
) -> Result<Vec<LinkResolution>, IpcError> {
    state.resolve_links_off_thread(args).await
}

/// `note_anchors(args) -> Result<IndexRead<NoteAnchors>, IpcError>`
///
/// # Errors
///
/// As [`AppState::note_anchors`].
#[tauri::command]
pub async fn note_anchors(
    state: State<'_, Arc<AppState>>,
    args: NotePathArgs,
) -> Result<IndexRead<NoteAnchors>, IpcError> {
    state.note_anchors_off_thread(args).await
}

/// `type_registry() -> Result<IndexRead<TypeRegistry>, IpcError>`
///
/// Never waits for the index. Off the webview thread, like `backlinks`.
///
/// # Errors
///
/// As [`AppState::type_registry`].
#[tauri::command]
pub async fn type_registry(
    state: State<'_, Arc<AppState>>,
) -> Result<IndexRead<TypeRegistry>, IpcError> {
    state.type_registry_off_thread().await
}

/// `note_warnings(args) -> Result<IndexRead<Option<NoteWarnings>>, IpcError>`
///
/// Never waits for the index. Off the webview thread, like `backlinks`.
///
/// # Errors
///
/// As [`AppState::note_warnings`].
#[tauri::command]
pub async fn note_warnings(
    state: State<'_, Arc<AppState>>,
    args: NotePathArgs,
) -> Result<IndexRead<Option<NoteWarnings>>, IpcError> {
    state.note_warnings_off_thread(args).await
}

/// `create_folder(args) -> Result<FolderCreated, IpcError>`
///
/// # Errors
///
/// As [`AppState::create_folder`].
#[tauri::command]
pub async fn create_folder(
    state: State<'_, Arc<AppState>>,
    args: CreateFolderArgs,
) -> Result<FolderCreated, IpcError> {
    state.create_folder_off_thread(args).await
}

/// `open_tree(on_message: Channel<TreeMessage>) -> Result<(), IpcError>`
///
/// Starts the tree stream on the channel and returns at once (ADR-0015). The channel is
/// ordered and lossless; a send that fails (the webview reloaded) ends the stream
/// quietly, and the reload's own `open_tree` starts a fresh one from the root.
///
/// # Errors
///
/// As [`AppState::open_tree`].
#[tauri::command(async)]
pub fn open_tree(
    state: State<'_, Arc<AppState>>,
    on_message: Channel<TreeMessage>,
) -> Result<(), IpcError> {
    let send: TreeSender = Arc::new(move |message| on_message.send(message).is_ok());
    state.open_tree(send)
}

/// `mark_tree(args)`: the front end's two FR-VLT-01 marks. Synchronous, lock-free, and
/// never waits behind the stream (`TreeSession::progress`).
#[tauri::command]
pub fn mark_tree(state: State<'_, Arc<AppState>>, args: MarkTreeArgs) {
    state.mark_tree(&args);
}

/// `note_opened(args) -> Result<(), IpcError>`
///
/// # Errors
///
/// As [`AppState::note_opened`].
#[tauri::command]
pub async fn note_opened(
    state: State<'_, Arc<AppState>>,
    args: NoteBufferArgs,
) -> Result<(), IpcError> {
    state.note_opened_off_thread(args).await
}

/// `note_closed(args)`
#[tauri::command(async)]
pub fn note_closed(state: State<'_, Arc<AppState>>, args: NoteBufferArgs) {
    state.note_closed(&args);
}

/// `save_patch(args) -> Result<FileWritten, IpcError>`: the editor's only save.
///
/// # Errors
///
/// As [`AppState::save_patch`].
#[tauri::command]
pub async fn save_patch(
    state: State<'_, Arc<AppState>>,
    args: SavePatchArgs,
) -> Result<FileWritten, IpcError> {
    state.save_patch_off_thread(args).await
}

/// `retry_index(args) -> Result<(), IpcError>`
///
/// Try an unavailable index again inside the open vault (task #394).
///
/// # Errors
///
/// As [`AppState::retry_index`].
#[tauri::command]
pub async fn retry_index(
    state: State<'_, Arc<AppState>>,
    args: RetryIndexArgs,
) -> Result<(), IpcError> {
    state.retry_index_off_thread(args).await
}

/// `flush_ack(args)`: the editor has submitted what it had pending; ends the bounded
/// wait before the vault closes (NFR-REL-01). Never fails.
#[tauri::command]
pub fn flush_ack(state: State<'_, Arc<AppState>>, args: FlushAckArgs) {
    state.flush_ack(&args);
}

/// `request_external_diff(args) -> Result<Option<ExternalChange>, IpcError>`
///
/// # Errors
///
/// As [`AppState::request_external_diff`].
#[tauri::command]
pub async fn request_external_diff(
    state: State<'_, Arc<AppState>>,
    args: NoteBufferArgs,
) -> Result<Option<ExternalChange>, IpcError> {
    state.request_external_diff_off_thread(args).await
}

/// `rebase_buffer(args) -> Result<Vec<Patch>, IpcError>`: *Keep mine* (ADR-0016 §4).
///
/// # Errors
///
/// As [`AppState::rebase_buffer`].
#[tauri::command]
pub async fn rebase_buffer(
    state: State<'_, Arc<AppState>>,
    args: RebaseBufferArgs,
) -> Result<Vec<Patch>, IpcError> {
    state.rebase_buffer_off_thread(args).await
}

/// `refused_names() -> Vec<RefusedName>`
///
/// FR-VLT-01. A read of the refusal log, not a walk; empty with no vault open. Runs
/// off the main thread (`async`) like every command that touches the vault.
#[tauri::command(async)]
#[must_use]
pub fn refused_names(state: State<'_, Arc<AppState>>) -> Vec<RefusedName> {
    state.refused_names()
}

/// The webview has composited its first frame.
///
/// `first_contentful_paint_ms` must be the `startTime` of the browser's own
/// `first-contentful-paint` `PerformancePaintTiming` entry — the Paint Timing API does
/// not report one until content has actually been painted, which is what makes this
/// argument evidence rather than a timestamp we simply trust (F-377; see
/// [`crate::startup`] and `app/src/startup.ts`). Returns the mark in milliseconds since
/// t0, on this process's own clock, so the shell can show its own number.
///
/// **This is the only way `t0_to_window_visible_ms` is ever set.** Nothing in Rust
/// stamps it, and this command refuses to stamp it from anything but genuine evidence.
///
/// Task #112 (F-396) adds two things to what task #105 built. `first_contentful_paint_ms`
/// is now `Option` because a webview with no Paint Timing support genuinely has nothing
/// to send — that case must be a *typed, recorded* rejection a reader can tell apart
/// from "the guard was never reached", not a raw IPC deserialisation failure against a
/// mandatory `f64` that produces no trace and no explanation at all. And
/// `raf1_ms`/`raf2_ms` — the two `requestAnimationFrame` callbacks' own timestamps,
/// already sent by `app/src/startup.ts` and previously ignored here — are now checked
/// against the paint entry: F-396(b) found that `first-contentful-paint` alone is sound
/// only as long as `app/index.html` stays contentless, a property nothing in this crate
/// asserts and that lives in a different file from this guard. See
/// [`startup::validate_paint_evidence`] for what the check actually verifies.
///
/// A one-line delegate to [`AppState::mark_first_paint`], like every other command
/// here (module doc) — F-397, task #113: the earlier version reached into
/// `state.startup` and called `validate_paint_evidence` itself, which put the
/// forwarding logic nowhere a test could drive it (`tauri::State` has no public
/// constructor outside the framework), and a mutation discarding the caller's
/// arguments for a hardcoded constant left every existing test green.
/// `AppState::mark_first_paint` is what a test now drives.
///
/// # Errors
///
/// As [`AppState::mark_first_paint`].
#[tauri::command]
pub fn mark_first_paint(
    state: State<'_, Arc<AppState>>,
    first_contentful_paint_ms: Option<f64>,
    raf1_ms: f64,
    raf2_ms: f64,
    points: PagePoints,
) -> Result<f64, startup::PaintEvidenceRejected> {
    state.mark_first_paint(first_contentful_paint_ms, raf1_ms, raf2_ms, points.0)
}

/// [`PaintPoints`] read from the whole of `mark_first_paint`'s arguments, among which the
/// page sends them flat (task #219). Never an error: points that cannot be read are none,
/// and the paint mark stands without them.
#[derive(Debug)]
pub struct PagePoints(pub PaintPoints);

impl PagePoints {
    fn read(body: &tauri::ipc::InvokeBody) -> Self {
        Self(match body {
            tauri::ipc::InvokeBody::Json(value) => {
                serde_json::from_value(value.clone()).unwrap_or_default()
            }
            tauri::ipc::InvokeBody::Raw(_) => PaintPoints::default(),
        })
    }
}

impl<'de, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R> for PagePoints {
    fn from_command(
        command: tauri::ipc::CommandItem<'de, R>,
    ) -> Result<Self, tauri::ipc::InvokeError> {
        Ok(Self::read(command.message.payload()))
    }
}

/// The file tree has been delivered: in P0, the last-open buffer is rendered and the
/// editor takes keystrokes.
///
/// This is **one of four** terms in "vault usable", not the whole of it. §3.4's binding
/// definition is its list of preconditions rather than its summary table row, and the
/// trace reports the latest of them — the shell having painted, the index open check
/// having finished, this, and the watcher having settled. A vault reported usable
/// before it is watched has a window in which an edit is silently missed; a vault
/// reported usable before the open check has finished cannot say what its index is
/// doing. Neither failure errors, which is why both are gates rather than notes.
///
/// `note` is what was rendered, or `None` if nothing was — which is recorded in the
/// trace so a fast number over an empty shell is legible as one.
///
/// The mark is taken first, on the calling thread (two atomic stores); remembering the
/// note writes the settings file, so that runs on the blocking pool (task #49). Tauri
/// requires an async command that borrows `State` to return a `Result`; this never fails.
#[tauri::command]
pub async fn mark_vault_usable(
    state: State<'_, Arc<AppState>>,
    note: Option<String>,
) -> Result<f64, IpcError> {
    state.startup.set_last_open(note.clone());
    state.startup.mark_buffer_rendered();
    if let Some(note) = note {
        let owned = Arc::clone(&state);
        let saved = offload::blocking(move || {
            owned.remember_open(&note).map_err(|message| IpcError::Io {
                path: String::new(),
                message,
            })
        })
        .await;
        if let Err(problem) = saved {
            eprintln!("serat: settings not saved: {problem:?}");
        }
    }
    Ok(state.startup.elapsed_ms())
}

/// `asset_info(args) -> Result<AssetInfo, IpcError>`
///
/// # Errors
///
/// As [`AppState::asset_info`].
#[tauri::command]
pub async fn asset_info(
    state: State<'_, Arc<AppState>>,
    args: AssetArgs,
) -> Result<AssetInfo, IpcError> {
    state.asset_info_off_thread(args).await
}

/// `not_local_list(args) -> Result<IndexRead<NotLocalList>, IpcError>`
///
/// # Errors
///
/// As [`AppState::not_local_list`].
#[tauri::command]
pub async fn not_local_list(
    state: State<'_, Arc<AppState>>,
    args: NotLocalListArgs,
) -> Result<IndexRead<NotLocalList>, IpcError> {
    state.not_local_list_off_thread(args).await
}

/// `unread_notes_list(args) -> Result<IndexRead<UnreadNotesList>, IpcError>`
///
/// # Errors
///
/// As [`AppState::unread_notes_list`].
#[tauri::command]
pub async fn unread_notes_list(
    state: State<'_, Arc<AppState>>,
    args: UnreadNotesListArgs,
) -> Result<IndexRead<UnreadNotesList>, IpcError> {
    state.unread_notes_list_off_thread(args).await
}

/// `hydrate(args) -> Result<Hydrated, IpcError>`
///
/// # Errors
///
/// As [`AppState::hydrate`].
#[tauri::command]
pub async fn hydrate(
    state: State<'_, Arc<AppState>>,
    args: HydrateArgs,
) -> Result<Hydrated, IpcError> {
    state.hydrate_off_thread(args).await
}

/// `hydrate_cancel(args) -> Result<(), IpcError>`
///
/// # Errors
///
/// As [`AppState::hydrate_cancel`].
#[tauri::command(async)]
pub fn hydrate_cancel(state: State<'_, Arc<AppState>>, args: HydrateArgs) -> Result<(), IpcError> {
    state.hydrate_cancel(args)
}

/// `read_asset_range(args) -> Result<ArrayBuffer, IpcError>`: raw bytes, not JSON.
///
/// # Errors
///
/// As [`AppState::read_asset_range`].
#[tauri::command]
pub async fn read_asset_range(
    state: State<'_, Arc<AppState>>,
    args: ReadAssetRangeArgs,
) -> Result<tauri::ipc::Response, IpcError> {
    state
        .read_asset_range_off_thread(args)
        .await
        .map(tauri::ipc::Response::new)
}

#[cfg(test)]
mod page_points_tests {
    use super::*;
    use tauri::ipc::InvokeBody;

    /// TC-246: the points travel flat among the paint call's arguments.
    #[test]
    fn the_points_are_read_from_among_the_paint_arguments() {
        let body = InvokeBody::Json(serde_json::json!({
            "firstContentfulPaintMs": 12.0, "raf1Ms": 1.0, "raf2Ms": 2.0,
            "timeOriginMs": 1000.0, "entryRunMs": 1.0, "modulesRunMs": 2.0, "mountedMs": 3.0,
            "frame1Ms": 4.0, "frame2Ms": 5.0, "paintSentMs": 6.0,
        }));
        assert_eq!(
            PagePoints::read(&body).0,
            PaintPoints {
                time_origin_ms: Some(1000.0),
                entry_run_ms: Some(1.0),
                modules_run_ms: Some(2.0),
                mounted_ms: Some(3.0),
                frame1_ms: Some(4.0),
                frame2_ms: Some(5.0),
                paint_sent_ms: Some(6.0),
            }
        );
    }

    /// TC-246: an older page, or points that cannot be read, give none and no error.
    #[test]
    fn points_that_are_missing_or_unreadable_are_none() {
        for body in [
            InvokeBody::Json(serde_json::json!({ "raf1Ms": 1.0, "raf2Ms": 2.0 })),
            InvokeBody::Json(serde_json::json!({ "timeOriginMs": "soon" })),
            InvokeBody::Raw(Vec::new()),
        ] {
            assert_eq!(PagePoints::read(&body).0, PaintPoints::default());
        }
    }
}
