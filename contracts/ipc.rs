//! Serat IPC contract — P0, plus the P1 subset (task #7).
//!
//! Serves:  FR-VLT-01, FR-VLT-02, FR-VLT-03, NFR-PRF-01, NFR-MNT-01, NFR-REL-02;
//!          P1: FR-VLT-04, FR-VLT-05, FR-VLT-08, FR-NAV-01, FR-NAV-02, FR-NAV-04,
//!          FR-NAV-06, FR-STR-03, FR-EDT-03, FR-EDT-10, FR-BIN-01, FR-BIN-02,
//!          FR-BIN-03, FR-BIN-11, FR-BIN-12, NFR-CMP-04, NFR-USE-01
//! Honours: ADR-0007 (generated TypeScript from Rust), ADR-0002 (rebuild, never
//!          migrate), ADR-0001 (the index is reached through one actor; no
//!          command handler ever opens it)
//! Design:  docs/03-design/architecture.md §2.2, §3.2, §3.4, §6.1;
//!          schema/001_init.sql (`index_meta`); threat-model.md T-06
//!
//! This is the contract between `crates/serat-app` and `app/`, not a sketch.
//! tauri-app-dev implements exactly these commands and emits exactly these
//! events; the TypeScript is generated from these types by `ts-rs` (ADR-0007)
//! and never hand-written, and CI fails if the committed output is stale
//! (NFR-MNT-01).
//!
//! # Where this file lives
//!
//! It is the design artifact. `serat-app` takes it as its `ipc` module — by
//! `#[path = "../../../contracts/ipc.rs"] mod ipc;` or by moving it into the
//! crate and leaving a pointer here; tauri-app-dev's call, because the wiring is
//! cheap to change and the shape is not. It compiles anywhere `serde` and
//! `ts-rs` are available and depends on nothing else, deliberately: a contract
//! that drags in the implementation is not a contract.
//!
//! `serat-app` will need, in its `Cargo.toml`:
//!
//! ```toml
//! serde = { workspace = true }
//! ts-rs = "12"
//! ```
//!
//! # Generating the TypeScript
//!
//! `#[ts(export)]` writes each type when the crate's tests run, so the generator
//! is `cargo test -p serat-app` and the destination is set once, by environment,
//! rather than repeated on every type:
//!
//! ```sh
//! TS_RS_EXPORT_DIR=../app/src/ipc/generated cargo test -p serat-contracts
//! ```
//!
//! The path is relative to the CRATE directory, not the workspace root — which
//! is why it starts with `../`, and is worth knowing because the version without
//! it silently writes a whole tree to `contracts/app/` and reports success.
//!
//! The output is committed, and CI regenerates and fails on a diff — which is
//! the whole of NFR-MNT-01 and the reason ADR-0007 chose generation over
//! agreement. This was verified against ts-rs 12.0.1: all ten types export, the
//! tagged enums become discriminated unions on `kind`, and the doc comments here
//! arrive in the `.ts` files as TSDoc, so the front end reads the same rules
//! this file states without anyone copying them.
//!
//! # What P0 has
//!
//! Open a vault, read one file, write one file, and know what the index is
//! doing. Four commands and one event. That is the whole surface.
//!
//! # What P1 adds (task #7) — the section headed "P1" at the end of this file
//!
//! | Surface | Commands / channels / events | Design |
//! |---|---|---|
//! | File tree | `open_tree` + `Channel<TreeMessage>` (streaming), `mark_tree` | ADR-0015, §3.5 |
//! | Creating notes and folders | `write_file` with `base_hash: None` (a note), `create_folder` (a folder) | FR-VLT-11, ADR-0016, T-07 |
//! | Choosing a vault | `choose_vault` (native dialog, no path parameter); `open_last_vault` (*Try again* at the start screen, no arguments; task #464) | T-08 |
//! | A launch folder that does not answer at once | `BootInfo::opening`, `launch_result` (no arguments; task #468, not built) | §3.4 |
//! | Editor buffers | `note_opened`, `note_closed`, `save_patch`, `request_external_diff`, `rebase_buffer`, event `note://external-change`, `flush_ack` + event `app://closing` (bounded flush before close) | ADR-0016, §3.3 |
//! | Invalidation | event `index://changed` (throttled, invalidation only) | §3.1 step 6 |
//! | Switcher + link completion | `switcher_query` | §9.2 |
//! | Search, property lookup | `search` | §4.5 R1/R3 |
//! | Backlinks | `backlinks` | §4.5 R2 |
//! | Declared types, and what a note's type says is wrong with it (P2) | `type_registry`, `note_warnings` | §5.6, ADR-0021, tasks #365, #370 |
//! | Links in the editor | `resolve_links` (batched per viewport), `note_anchors` | §9.3 |
//! | Assets | `asset_info`; bytes via the `serat-asset` scheme (not a command); fallback `read_asset_range` (raw bytes) | §7.4, ADR-0017 |
//! | Settings, command registry | `get_ui_settings`, `set_live_preview`, `set_keybinding`, `set_ui_theme` | §9.3, FR-PLT-05, NFR-USE-03 |
//! | Online-only files | `not_local_list`, `hydrate`, `hydrate_cancel`, event `vault://hydrating` | ADR-0018, FR-VLT-12 |
//! | Names the vault cannot show | `refused_names`; the count rides on `IndexStatus::refused_names` | FR-VLT-01, task #34 |
//! | `.serat/` ignore offer | `gitignore_offer_status`, `append_gitignore_entry`, `decline_gitignore_offer` | NFR-CMP-04, T-06 |
//! | Settings values replaced at load | `BootInfo::settings_problems` (launch only: settings are read once) | NFR-USE-03, US-29, US-38, task #263 |
//! | Which vault is open | `BootInfo` (`window.__SERAT_BOOT__`, launch), event `vault://opened` (every later open) | §3.4, task #79 |
//!
//! `write_file` stays, and in P1 its **only** job is creating a note: the editor
//! saves through `save_patch` (ADR-0016). Extraction state (`ExtractionState`) is
//! P2's, with extraction.
//!
//! **Streaming**, stated per surface because the front end must treat them
//! differently: the tree is an ordered, lossless per-session `Channel`;
//! `Channel::send` never blocks, so the transport guarantees ordering and
//! nothing else. What bounds the backlog is ADR-0015 §2's batching (at most
//! 256 KiB or 16 ms of walking per message), not the channel;
//! `note://external-change` is an event (unthrottled, unordered against command
//! responses — ADR-0016's ordering rule is what makes that safe);
//! `index://changed` and `index://status` are throttled and are for invalidation,
//! never for establishing that something happened (§3.4). Everything else is
//! request/response.
//!
//! **ACL (ADR-0012).** Every P1 command above is granted to the `main` window in
//! `capabilities/default.json`, and the app manifest names them all. `open_vault`
//! stays withheld: a webview must not move the boundary T-07 guards, which is why
//! a user-initiated open is `choose_vault`, whose only input is the user's choice
//! in a native dialog. `open_last_vault` opens only the folder the user opened last.
//!
//! P2 adds the query surface — `query` (rows capped at 500, so one answer and no
//! stream), cell anchors and write-back; P4 the proposal queue. None of them
//! changes a type below. They are added beside them.
//!
//! # Five rules that hold for every command here
//!
//! 1. **No command blocks on the index.** Reading and writing a file is a vault
//!    operation and completes whatever the index is doing (design goal 2). A
//!    command that needs the index returns the current `IndexState` instead of
//!    waiting; in P0 no command needs it, which is why none of them can fail
//!    because of it.
//! 2. **Every path crossing this boundary is vault-relative, `/`-separated and
//!    canonical**, the `VaultPath` of `serat-core`. Absolute paths, `..`
//!    segments and symlinks leaving the vault are refused with
//!    `IpcError::PathEscapesVault` before any filesystem call. The one
//!    exception is `OpenVaultArgs::root`, which is a host path by necessity.
//! 3. **Only Markdown files are writable**, and "Markdown" means exactly what
//!    `serat_core::VaultPath::is_markdown()` means — `.md` or `.markdown`.
//!    Anything else is `IpcError::NotWritable` — FR-BIN-19 and threat T-06.
//!    Enforced at the boundary because this is where an agent, an MCP client or
//!    a future feature would otherwise reach past it. Deferring to that one
//!    function rather than restating the rule is deliberate: an earlier draft
//!    said "`.md`", which would have walked, indexed and read a `README.markdown`
//!    and then refused to save it — over-refusing breaks C-01's plain-Markdown
//!    promise just as surely as under-refusing breaks T-06.
//! 4. **A write is optimistically locked on the file hash** (§6.1). The caller
//!    passes the hash it read; a mismatch returns `IpcError::StaleHash` with
//!    the current hash. That is an expected outcome, not a fault, and the UI
//!    resolves it in place — no modal on the write path (§9.1).
//! 5. **Integers that cross this boundary are `number`, not `bigint`.** Tauri's
//!    IPC is JSON, so an `i64` arrives in JavaScript as a `number` whatever the
//!    Rust type says. `ts-rs` maps 64-bit integers to `bigint` by default, which
//!    type-checks and then fails at run time the first time anyone writes
//!    `file.mtime_ms > 0n`. Every 64-bit field here therefore carries
//!    `#[ts(type = "number")]`, which is accurate rather than a convenience: a
//!    millisecond timestamp is about 1.8e12 and a file size fits comfortably
//!    below `Number.MAX_SAFE_INTEGER` at 9.0e15. A future field that could
//!    exceed that must cross as a string, and saying so must not be left to
//!    whoever adds it.
//! 6. **Errors are a closed set.** `IpcError` is the only error type that
//!    crosses, and `serat-app` maps `serat_core::VaultError` onto it with an
//!    exhaustive `match` and no `_` arm, so a new variant in the core taxonomy
//!    is a compile error here rather than a `String` at the boundary. That
//!    property is the entire point of NFR-MNT-01.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ============================================================================
// Commands
// ============================================================================

/// Arguments to `open_vault`.
///
/// `open_vault(args: OpenVaultArgs) -> Result<VaultOpened, IpcError>`
///
/// Serves FR-VLT-01, FR-VLT-02, NFR-PRF-01.
///
/// Points the application at a folder. Returns as soon as the root is
/// canonicalised and readable. It does **not** wait for the walk, the index
/// open, or a rebuild; all three report over `INDEX_STATUS_EVENT`. This is the
/// contract that keeps the window inside its 400 ms budget (§3.4): the front end
/// renders the shell from `VaultOpened` alone, and nothing in that value is
/// proportional to the size of the vault.
///
/// **It does not wait for the open check either**, and the ordinary value of
/// `VaultOpened::index` is therefore `IndexState::Opening`. The check is only
/// 5-8 ms on a warm index (task #68), which is what makes waiting for it
/// tempting — but it is 5-8 ms *when the index is healthy*, and the cases that
/// take longer are
/// exactly the ones where the window must already be up. Rule 1 has no
/// exceptions, including small ones.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenVaultArgs {
    /// Absolute host path the user chose. The one absolute path in this file.
    pub root: String,
}

/// Arguments to `retry_index`.
///
/// `retry_index(args: RetryIndexArgs) -> Result<(), IpcError>`
///
/// Try an unavailable index again, inside the open vault: the vault is not closed, its
/// id stays, no `vault://opened` is sent and the editor is not touched (task #394;
/// FR-VLT-04, NFR-REL-01, NFR-USE-02; architecture.md 3.4, *Trying an unavailable index
/// again*). The reply means the try has started, or that there was nothing to do
/// because the state is not [`IndexState::Unavailable`]. The first status of a try is
/// `Opening`; how it ends comes on `index://status`, and a `Ready` is followed by one
/// `index://changed`.
///
/// The only error is [`IpcError::VaultNotFound`]: `vault_id` is not the open vault's.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RetryIndexArgs {
    /// The open vault's id, so that a press which arrives after a switch does not
    /// restart the other vault's index.
    pub vault_id: String,
}

// `choose_vault() -> Result<Option<VaultOpened>, IpcError>` (task #151, US-01; takes no
// arguments, so it has no type of its own).
//
// Shows the native folder dialog and opens the folder the user picks. **The webview never
// sends a path**: the dialog is shown by `serat-app` and no `dialog:*` permission is granted
// to the webview, which is what lets `open_vault` stay withheld (ADR-0012). `Ok(None)` is a
// cancelled dialog and changes nothing. `Ok(Some(_))` is the same [`VaultOpened`] that
// [`VAULT_OPENED_EVENT`] carries, after the previous vault was flushed and closed; `Err` is
// as for `open_vault`, and the event can precede it (see [`VaultOpened::vault_id`]). The
// exception is `Err(VaultNotClosed)` (task #390): no event preceded it, and the previous
// vault is still open and untouched.

/// A vault is open. Everything else is still arriving.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VaultOpened {
    /// Canonicalised absolute root, for the title bar.
    pub root: String,
    /// Identifies this vault for the life of the session. Every other command is
    /// implicitly scoped to the open vault; the id exists so the front end can
    /// discard events that arrive after the user has switched away.
    ///
    /// Opaque, unique per open, and never parsed: the front end only ever
    /// compares it for equality. Its format is `serat-app`'s business and may
    /// change without this being a contract change.
    ///
    /// **How the webview learns it before any event carrying it can arrive**
    /// (task #79's ruling, architecture §3.4 "Which vault an event belongs to"):
    /// for the vault opened at launch, from [`BootInfo::vault_id`]; for every
    /// later open in the same window, from [`VAULT_OPENED_EVENT`], whose payload
    /// is this type and which is emitted before anything else that carries the
    /// new id. `index_status` is a poll for status, not the way the id is learnt.
    pub vault_id: String,
    /// What the index was found to be by the open check (§3.4), before any
    /// rebuild has made progress. `IndexState::Rebuilding` here is a normal
    /// outcome and not a failure (NFR-REL-02).
    pub index: IndexState,
}

/// Arguments to `read_file`.
///
/// `read_file(args: ReadFileArgs) -> Result<FileContents, IpcError>`
///
/// Serves FR-VLT-02. Reads the filesystem, never the index: the file is the
/// truth (design goal 1), and the index may be mid-rebuild or absent entirely.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReadFileArgs {
    /// Vault-relative, `/`-separated.
    /// An online-only file answers `IpcError::NotLocal` and nothing is read; `hydrate`
    /// downloads it first (ADR-0018 item 10).
    pub path: String,
}

/// A file, as read from disk.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileContents {
    /// Vault-relative path, echoed back.
    pub path: String,
    /// UTF-8 contents. A file that is not valid UTF-8 returns
    /// `IpcError::NotUtf8` rather than being lossily decoded: a lossy read
    /// followed by a save silently rewrites the user's bytes, which design goal
    /// 1 and C-04 both forbid.
    pub text: String,
    /// BLAKE3 of the bytes on disk at the moment of the read, lowercase hex —
    /// the wire form of `serat_core::ContentHash`. The caller passes it back as
    /// `WriteFileArgs::base_hash`; it is the stale guard of §6.1.
    pub hash: String,
    /// Filesystem mtime in unix **milliseconds**, the unit and the name
    /// `serat_core::NoteMeta::mtime_ms` uses. One concept, one unit, one name
    /// across the boundary.
    #[ts(type = "number")]
    pub mtime_ms: i64,
    /// Byte length on disk. Not `text.len()`: the front end should not have to
    /// re-encode to learn how large the file was.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// Arguments to `write_file`.
///
/// `write_file(args: WriteFileArgs) -> Result<FileWritten, IpcError>`
///
/// Serves FR-VLT-02, FR-VLT-03. Writes by temp-file-and-rename (§6.1 step 5).
/// The write records **no** echo (§3.2): a hash is recorded only after a
/// successful submit to the index, and in P0 this command has no submit behind
/// it. So the watcher sees the rename, matches nothing, and indexes the note.
/// That is correct, and it puts the write on FR-VLT-04's 500ms path rather
/// than NFR-PRF-03's 50ms one — a save timed through this command is a
/// *watcher* number. NFR-PRF-03 measures the save path of §3.1.1, which
/// arrives with the direct submit in I5.
///
/// **From P1 this command only creates notes** (`base_hash: None`). Editor saves
/// go through `save_patch` (ADR-0016), because CodeMirror joins lines with `\n`
/// and a whole-document save would rewrite every line ending of a CRLF note.
/// `serat-app` refuses a `Some(base_hash)` here with `IpcError::NotWritable`
/// once `save_patch` lands, so the old path cannot be reached by accident. The
/// byte-range patcher of ADR-0008 (view write-back) arrives in P2 as another
/// separate command. This command never becomes either path — both patch a
/// range and this writes a document, and conflating them is how C-04 gets
/// broken by accident.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WriteFileArgs {
    /// Vault-relative, `/`-separated. Must end in `.md` (rule 3).
    pub path: String,
    /// The full new contents.
    pub text: String,
    /// The hash the caller last read. `None` asserts the file does not exist,
    /// which is how a new note is created — and why creating a note over an
    /// existing one is a `IpcError::StaleHash` rather than a silent overwrite.
    pub base_hash: Option<String>,
}

/// A file was written.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileWritten {
    /// Vault-relative path, echoed back.
    pub path: String,
    /// BLAKE3 of what is now on disk, lowercase hex. The caller keeps it as the
    /// next `base_hash`.
    pub hash: String,
    /// Filesystem mtime of the written bytes, unix milliseconds, taken before the
    /// rename and so never newer than `hash` describes (ADR-0015 section 2). See
    /// `FileContents::mtime_ms`. `0` means unknown: treat the file as changed.
    #[ts(type = "number")]
    pub mtime_ms: i64,
    /// Byte length after the write.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// The extraction queue's state (task #294).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExtractionStatus {
    /// Pending files are being extracted.
    On,
    /// No new extraction for the rest of the session (NFR-SEC-03).
    Off {
        /// Why.
        reason: ExtractionReason,
        /// What could not be applied, in the system's words, for showing beside the
        /// reason (task #258). At most 512 bytes, cut at a character boundary. No path
        /// and no account, vault, folder or file name of the user's machine; a name
        /// inside the container's own folder, which is Serat's, may be in it. No
        /// document text. Its language is the system's, so no code branches on it: it
        /// is plain text to show.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        detail: Option<String>,
    },
    /// This installation cannot extract.
    Unavailable {
        /// Why.
        reason: ExtractionReason,
    },
}

/// Why extraction is off or unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionReason {
    /// The operating system cannot confine a worker here. Goes with `off`.
    ConfinementUnavailable,
    /// No worker program is beside the application. Goes with `unavailable`.
    WorkersMissing,
    /// The queue could not be started. Goes with `unavailable`.
    StartFailed,
}

/// Why the index is behind, as the user is told (architecture 3.1.2, rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BehindCause {
    /// Another program is using the index.
    Locked,
    /// No room on the disk.
    DiskFull,
    /// The index may not be written.
    ReadOnly,
    /// Anything else, damage included.
    Other,
}

/// `index_status() -> IndexStatus`
///
/// Serves NFR-PRF-01, NFR-REL-02. A poll returning the same value the event
/// channel pushes, for a front end that subscribed late or reloaded. It never
/// blocks and never touches SQLite: it reads the status the actor last
/// published, which is what lets it be called from a render path.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct IndexStatus {
    /// The vault this status belongs to. A front end that has switched vaults
    /// discards statuses that do not match.
    pub vault_id: String,
    /// What the index is doing.
    pub state: IndexState,
    /// Milliseconds since process start. The cold-start benchmark (NFR-PRF-01)
    /// reads this instead of timing an IPC round trip, so the number it reports
    /// is the application's, not the harness's.
    #[ts(type = "number")]
    pub since_process_start_ms: u64,
    /// How many file names in this vault the walk and the watcher could not turn
    /// into a vault path and so do not show (task #34's `Vault::refusals()`;
    /// mostly Windows-only name rules: `:`, device names, a trailing dot or
    /// space). FR-VLT-01, design goal 5: a file Serat cannot show is reported,
    /// never silently absent. The front end renders it as one status fact, "N
    /// names not shown", and fetches the list behind it with `refused_names`.
    ///
    /// The count is of distinct paths: `RefusalLog::len()`, the length of the
    /// `refused_names` list. It saturates at [`REFUSED_NAMES_CAP`], and at the
    /// cap the front end says "1000 or more". It does not add
    /// `RefusalLog::overflowed()`. That counter counts refusal events past the
    /// cap, not distinct paths, because an unstored path the watcher refuses
    /// twice is counted twice. Adding it would overstate the number of names.
    /// `None` (absent on the wire) means serat-app is not counting yet, or no
    /// vault is open. It never means zero, so the front end shows nothing for
    /// it rather than "0 names not shown".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub refused_names: Option<u32>,
    /// The index's write-ahead log is pinned, and this is its size in bytes. Serves
    /// NFR-PRF-03, NFR-REL-01, task #56 (architecture §2.2 "WAL checkpoints"). The
    /// front end renders it as one quiet status fact, **"index WAL pinned"** with the
    /// size, never as an error or a modal.
    ///
    /// A checkpoint cannot pass a reader that holds a read transaction, so the index
    /// holds the invariant that no reader keeps one outside a single read call. If the
    /// WAL nevertheless passes 64 MiB, the checkpointer reports it here, tries one
    /// `RESTART` at idle, and, if that fails, leaves this fact in place until a
    /// checkpoint completes: there is no further `RESTART`, while a `PASSIVE`
    /// keeps retrying every 2 s as long as there are new frames. The status is
    /// re-emitted when the fact appears or clears, not as the size moves. The
    /// index still works; only disk use is affected.
    /// `None` (absent on the wire) means the WAL is not pinned, or no vault is open.
    /// It is a fact about a defect, so it is never `Some(0)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub wal_pinned_bytes: Option<u64>,
    /// The background index check found this many problems and the index is being rebuilt
    /// (task #69; NFR-REL-01, NFR-REL-02, ADR-0002). After an unclean shutdown, once the
    /// writer has been idle, serat-app runs SQLite's `PRAGMA quick_check` on the index; a
    /// damaged page the open-time checks do not read ends in a rebuild, as every broken index
    /// does. The front end renders it as one quiet status fact, **"index check found
    /// problems, rebuilding"**, beside the `Rebuilding` state it accompanies, never as an
    /// error or a modal. It is cleared when the rebuild finishes. Present only while true,
    /// never `Some(0)`; `None` (absent on the wire) means no check has found anything, or none
    /// ran. There is no command to request a check (none exists in this contract, and this
    /// task adds none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub index_check_problems: Option<u32>,
    /// How many files the index lists by path only because they are stored online only
    /// (ADR-0018 item 10). Absent until the index has been read, and with no vault open;
    /// it then means "not counting", never zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub not_local: Option<u32>,
    /// How many notes the index holds by name only because Serat could not read them, or
    /// could not make sense of what it read ([`UnreadReason`]; task #402, US-05,
    /// FR-NAV-01, FR-VLT-01). Present only while `state` is `Ready` and the notes have
    /// been counted; absent means "not counted", and `Some(0)` means there are none. Sent
    /// again when it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unread_notes: Option<u32>,
    /// Search is behind (task #423; FR-VLT-04, FR-NAV-02, NFR-USE-01): changes on disk,
    /// one note's or all of them, have not reached the index for 10 seconds, or the index
    /// is damaged. Search, backlinks and queries still answer from what it stored before,
    /// and may miss some changes. Says nothing about whether a note is saved. Present only
    /// while `state` is `Ready`; absent means it is not behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub behind: Option<BehindCause>,
    /// Whether text is being extracted from binaries (task #294; FR-BIN-07, FR-BIN-10,
    /// NFR-USE-03, ADR-0024 Amendment 3). Absent until the extraction queue has been
    /// started, which is after the index is `Ready` and caught up, and with no vault
    /// open. Text already cached stays searchable in every state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub extraction: Option<ExtractionStatus>,
    /// The open vault's root, in `VaultOpened::root`'s form. Filled in the answer of the
    /// `index_status` command only, never in the event (task #391): a page that was
    /// reloaded learns from it which vault is open. Absent with no vault open.
    /// `serat-app` also sends the status once more right after it has installed a
    /// vault, so there is always an event after which the command names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root: Option<String>,
}

/// The most refused names the log holds, the status counts and `refused_names`
/// returns. It matches serat-vault's `RefusalLog` bound (task #34). The log keeps
/// the first 1000 distinct paths, and counts later new ones in `overflowed()`
/// without storing them, so memory stays bounded on a vault full of names one
/// platform cannot hold.
pub const REFUSED_NAMES_CAP: u32 = 1000;

/// `refused_names() -> Vec<RefusedName>`
///
/// Serves FR-VLT-01 (design goal 5). The list behind `IndexStatus::refused_names`:
/// every file name the walk or the watcher refused, with the reason, at most
/// [`REFUSED_NAMES_CAP`] entries, ordered by path in byte order. **One entry per
/// distinct path**: `RefusalLog` is keyed by path, so a path refused again (the
/// watcher sees it change) replaces its reason rather than adding an entry.
/// **Entries leave when the watcher sees the file gone, or at the next walk that
/// covers it, whichever comes first** (serat-vault's `RefusalLog::replace_scope`): a
/// walk of a directory (`walk_tree`, `walk_dir`) replaces only the entries at or
/// below it with what it found, and only a whole-vault walk clears every entry and
/// resets the overflow count behind [`REFUSED_NAMES_CAP`]. A lost event can leave a
/// name listed until that walk. The list is a report, never a path a command acts on.
/// **A read, not a
/// wait (ADR-0007)**: it returns the log as it stands and never triggers a walk.
/// An empty list when nothing was refused or no vault is open. Granted to `main`
/// in the ACL (ADR-0012). It takes no argument and reveals only names inside the
/// open vault, which the user can already see in their own file manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RefusedName {
    /// The name as found on disk, relative to the vault root, `/`-separated.
    /// It is not a `VaultPath`, because it failed to become one. It is for
    /// display only and is never passed back to a command.
    pub path: String,
    /// Why it was refused, for the user (for example "contains a `:`, which is
    /// a drive prefix or an NTFS alternate data stream on Windows").
    pub reason: String,
}

/// The command name for [`RefusedName`]'s list.
pub const REFUSED_NAMES_COMMAND: &str = "refused_names";

// ============================================================================
// Events
// ============================================================================

/// The one event channel P0 has. Its payload is `IndexStatus`.
///
/// Emitted on every state transition and, while rebuilding, throttled to ten per
/// second (§3.1 step 6). A rebuild that emitted per note would spend its time in
/// the IPC bridge instead of in the parser, which is the failure this throttle
/// exists to prevent rather than a politeness.
///
/// Naming: `<domain>://<event>`. §3.1 writes this event as `index.changed` in
/// prose; the transport name is `index://changed` when P1 adds it. tauri-app-dev
/// confirms the permitted character set against Tauri v2 at S1 and tells the
/// architect if `://` is not usable, in which case this constant changes and
/// nothing else does.
pub const INDEX_STATUS_EVENT: &str = "index://status";

/// One settings value that could not be used, and what is in use instead
/// (task #263; NFR-USE-03, US-29, US-38). Both strings come from a hand-edited
/// file: the front end renders them as text only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SettingsProblem {
    /// Dotted settings key, such as `ui.theme`. **Empty when the whole file
    /// could not be used** and every setting is at its default.
    pub key: String,
    /// What the file held, or why it could not be read; at most 64 characters.
    pub found: String,
    /// What is in use instead.
    pub replaced_with: String,
}

/// What `window.__SERAT_BOOT__` holds: the webview's facts before its first line
/// of script runs, set by an initialization script on the main window (§3.4).
/// Not a command and not an event, so it adds nothing to the ACL (ADR-0012): it is
/// the process's own arguments and the vault the process opened at launch, all
/// known before the window exists. Serves FR-VLT-01, FR-VLT-04, NFR-PRF-01.
///
/// Generated into TypeScript like every other type here (ADR-0007), so `app/`
/// reads the generated `BootInfo` rather than a hand-written mirror.
///
/// **Contract ahead of implementation.** serat-app today serialises a private
/// struct with `vault`, `open` and `exit_after_ready` and no `vault_id`. #79's
/// follow-up `[P1/impl] Boot the webview with vault_id and emit vault://opened`
/// (tauri-app-dev) replaces it with this type, and
/// `[P1/impl] Adopt BootInfo and vault://opened as the vault-id source`
/// (vue-frontend-dev) switches `app/src/env.d.ts` to the generated type. The
/// field #79 adds is optional on the wire, so neither side breaks first.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BootInfo {
    /// Canonical vault root, if one was opened at launch. Display only.
    pub vault: Option<String>,
    /// That vault's `VaultOpened::vault_id`; `Some` exactly when `vault` is
    /// `Some`. `None` (absent) until serat-app fills it. The front end then
    /// adopts the id from an `index_status` poll, under four restrictions:
    /// only at launch, only while this field is absent, never once
    /// `vault://opened` has been seen, and never an empty id. The poll is not
    /// ordered against events: an answer computed before a switch's close
    /// carries the OLD id, and one computed between the old vault's close and
    /// the new one's install carries `vault_id: ""`. Either can arrive after
    /// `vault://opened`, so an unrestricted fallback would adopt a dead id.
    /// The fallback is today's behaviour, and it is why this field can land
    /// in the contract first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub vault_id: Option<String>,
    /// Vault-relative note to render, if any.
    pub open: Option<String>,
    /// Whether this process is a benchmark run (`--exit-after-ready`).
    pub exit_after_ready: bool,
    /// What loading the settings file replaced with a default (task #263). Empty
    /// is absent on the wire. Settings are read once, at launch, so there is no
    /// event for this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<SettingsProblem>>")]
    pub settings_problems: Vec<SettingsProblem>,
    /// The remembered vault's path, if launch left that folder alone because it is empty
    /// or cannot be found (task #464; FR-VLT-01, NFR-USE-02, US-01; architecture 3.4,
    /// gap a). Display only: *Try again* is `open_last_vault`, which takes no path.
    ///
    /// Absent if a vault was opened, nothing was remembered, `--vault` or a benchmark flag
    /// was given, or the open failed for another reason. A folder that is there but cannot
    /// be listed is opened, not left, so no reason is needed beside the path. Not updated
    /// after launch: the front end ignores it once a vault has been open in this window,
    /// also after a reload, when this value arrives again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub vault_left: Option<String>,
    /// The folder launch was to open, if this value carries no vault for it: it had not
    /// answered when the window was built, or the open failed (task #468, not built;
    /// NFR-PRF-01, FR-VLT-01, NFR-USE-02, US-01; architecture 3.4, *When the launch folder
    /// does not answer at once*). `vault`, `vault_id`, `open` and `vault_left` are then
    /// absent, and the front end asks `launch_result`. Display only.
    ///
    /// Never set if nothing was to be opened, or under a benchmark flag. Not updated after
    /// launch, and **not** ignored like `vault_left` once a vault has been open: the front
    /// end asks on every load, and `launch_result` knows whether this is out of date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opening: Option<String>,
}

/// How the open at launch ended, for a page whose `BootInfo` has `opening`: the answer of
/// `launch_result` (task #468, not built; NFR-PRF-01, FR-VLT-01, NFR-USE-02, US-01).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum LaunchEnd {
    /// The launch vault is installed, so its file tree can be asked for.
    Opened {
        /// Its id. The vault itself comes from `vault://opened` or `index_status`; if the
        /// page's vault has another id, this answer is out of date and is dropped.
        vault_id: String,
        /// The note `BootInfo::open` would have named, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        open: Option<String>,
    },
    /// The remembered folder is empty or cannot be found: `BootInfo::vault_left`'s case.
    /// The path is `BootInfo::opening`.
    Left,
    /// It could not be opened for another reason. A `--vault` that cannot be found is
    /// this and not `left`. `open_last_vault` is no way on from here.
    Failed {
        /// The id, if the vault had been announced before it failed. A page that has
        /// adopted it has no vault open now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        vault_id: Option<String>,
        /// Why.
        error: IpcError,
    },
    /// Another vault has been announced since the process started, or the window is
    /// closing. Nothing more comes of the launch open.
    Overtaken,
}

/// Event `vault://opened`: a vault was opened in this window after launch
/// (`choose_vault`, `open_last_vault`, task #80's in-window switch, or a launch open that
/// the window did not wait for, task #468). Payload: [`VaultOpened`],
/// the same value the command returns. Serves FR-VLT-01, FR-VLT-04; task #79.
///
/// **Ordering guarantee.** serat-app emits it from `open_vault_with` after the
/// new `vault_id` is minted and the old vault is closed (its `app://closing`
/// already emitted and its flush awaited), and **before** the new vault's index
/// actor, watcher, consumer and tree session exist. Those are the only emitters
/// of an event carrying the new id, so this emit is enqueued before any of
/// theirs, and Tauri delivers one window's events in the order they were
/// enqueued (tauri-app-dev's follow-up pins that with a test, since it is
/// Tauri's property and not ours). The front end therefore knows the id before
/// the first `index://status`, `index://changed`, `note://external-change`,
/// `tree://status` or `app://closing` for that vault can arrive. The
/// `choose_vault` response carries the same id but is **not** ordered against
/// events (the streaming rule in this file's header), which is why it cannot be
/// the source.
///
/// **It can precede a failed open.** The emit comes after the id is minted and
/// before three steps that can still fail and return through `?`: building the
/// switcher, spawning the index actor and spawning the vault thread. If one
/// fails, `choose_vault` answers `Err`. The front end then treats the window
/// as having **no vault open**. Three rules then hold (task #103, on #90's
/// implementation). `Err(VaultNotClosed)` is not such a failure: it comes before the
/// emit, and the previous vault stays open (task #390).
///
/// 1. **An `index://status` for the announced id may be emitted before the
///    `Err`, and may be delivered after it.** The index actor exists from
///    `IndexActor::spawn`, so a later step's failure can follow a status the
///    actor already published. Commands and events are not ordered against
///    each other.
/// 2. **After the `Err`, the front end drops every event that carries the
///    announced id.** No vault is open, so no id is current. It keeps the id
///    only to recognise those events and drop them, and it never re-adopts the
///    previous vault's id, because that vault was closed before the emit.
/// 3. **Nothing that carries the announced id is emitted after the `Err`
///    returns.** On the failure path serat-app retires the publisher and joins
///    the actor with a bound before it answers. If the join passes its
///    deadline, the rebuild thread may still write `index.db`, but it emits
///    nothing.
///
/// tauri-app-dev's #90 tests this case ("emit, then a spawn fails") beside the
/// ordering test.
///
/// Not emitted for the vault opened at launch: the window does not exist yet,
/// and `BootInfo::vault_id` covers that case. Webview-safe: it carries the root
/// the user just chose, which `BootInfo::vault` already discloses for the
/// launch vault, and it grants nothing. `open_vault` itself stays withheld
/// (ADR-0012). **No ACL change:** listening comes from `core:default`, and
/// ADR-0012's pin covers commands only, so `capabilities/default.json` does not
/// name this event and the follow-up does not widen it.
///
/// **Contract ahead of implementation**, filled by the same follow-up as
/// [`BootInfo::vault_id`].
pub const VAULT_OPENED_EVENT: &str = "vault://opened";

// ============================================================================
// Index state
// ============================================================================

/// What the index is doing, in the terms the front end has to render.
///
/// The set is exhaustive and every member has a defined presentation (§3.4): a
/// quiet line in the status area, never a modal and never a blocking spinner.
/// Editing works in all of them, because editing reads and writes files and
/// never the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum IndexState {
    /// The open check has not finished. This is the **normal** value in the
    /// `VaultOpened` returned by `open_vault`, because that command does not
    /// wait for the check; the front end should render the shell in this state
    /// and expect a transition over `INDEX_STATUS_EVENT` a few milliseconds
    /// later. "Not known yet" is a state to render, not a null to interpret.
    ///
    /// **It can also last a whole rebuild, and then it says why (task #115).**
    /// Since #96, a re-open of a root whose previous index actor was detached
    /// still writing `index.db` (a failed open past `CLOSE_DEADLINE`, or a close
    /// during a rebuild) starts no actor until that one exits: ADR-0001 allows
    /// one writer. The open check has then not started, so the state is truly
    /// `Opening`, but "a few milliseconds" becomes "until the old rebuild ends",
    /// and the user is owed the reason (NFR-REL-02's rule for `Rebuilding`,
    /// applied here). Architecture §3.4, "Why the index can wait at
    /// `Opening`"; copy in `docs/03-design/ui/index-state-copy.md`.
    ///
    /// Not a separate variant on purpose: every consumer that treats `Opening`
    /// as "the check has not finished" (the `t_usable` mark, the publisher's
    /// terminal test, the front end's "not known yet") is right for this case
    /// too, and a new variant is one each of them could miss.
    Opening {
        /// Why the open check has not started yet. Absent is the ordinary
        /// case: the check is running and ends in milliseconds. Optional on
        /// the wire, so `{ "kind": "opening" }` stays valid in both
        /// directions; filled by serat-app (#117: a deferred re-open; #155: another
        /// process holds the index lock).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reason: Option<OpeningReason>,
    },

    /// Usable.
    Ready {
        /// `index_meta.note_count`, which the open check verified against
        /// `count(*) FROM notes`.
        note_count: u32,
    },

    /// Being built from the vault. Not an error, and the reason is shown,
    /// because "why is it rebuilding" is the first thing a user asks
    /// (NFR-REL-02, ADR-0002).
    Rebuilding {
        /// Why this rebuild started.
        reason: RebuildReason,
        /// Notes indexed so far.
        done: u32,
        /// Notes the walk has found so far. This grows while the walk runs, so
        /// a proportion computed from it can move backwards; render a count
        /// until `walk_complete` is true, and a bar afterwards.
        total: u32,
        /// Whether `total` has stopped moving.
        walk_complete: bool,
    },

    /// The index cannot be used: another session or program holds it, the directory
    /// is read-only, the disk is full, or a rebuild failed (§3.4). Search and
    /// queries are unavailable and the vault remains fully editable, which is
    /// design goal 1 doing its job. Serat does not try again by itself; the user may,
    /// with `retry_index`. This is the one index state the user has to act on, so it
    /// carries what they need to act with.
    Unavailable {
        /// Operator-readable explanation.
        message: String,
        /// The index path that could not be built.
        path: String,
    },
}

/// Why [`IndexState::Opening`] is lasting longer than the open check does.
///
/// A closed set, like [`RebuildReason`], so each member has copy the front end
/// renders (`docs/03-design/ui/index-state-copy.md`). Two members today (#117, #155); the
/// enum exists so that a further cause is an added variant and not a change of shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum OpeningReason {
    /// An index actor from an earlier open of this same vault root (identified
    /// by `serat_vault::FileIdentity`, not by path) is still running, usually
    /// finishing a rebuild, and holds `index.db`. This open's actor starts the
    /// moment it exits. Editing works meanwhile; search, backlinks and views
    /// wait. The old actor's publisher is retired, so there is no progress
    /// count to show and none is promised.
    PreviousIndexStillClosing,
    /// Another Serat process (a second window, or a benchmark run that is still finishing)
    /// holds this vault's index writer lock (`.serat/index.lock`, task #154). This open
    /// retries every 2 s, for at most 60 s, and then reports `Unavailable`. A lock a crashed
    /// process left to the operating system (Windows releases `LockFileEx` locks after a
    /// delay) clears on its own within that time. Editing works meanwhile; search,
    /// backlinks and views wait. Task #155.
    IndexHeldByAnotherProcess,
}

/// Why a rebuild is running.
///
/// Every outcome of the open check in architecture.md §3.4 has a variant here,
/// plus `UserRequested`, which the check cannot produce. The correspondence is
/// coverage, not ordering — §3.4 reaches `Corrupt` at both its second and its
/// last step, so there is no order to share. If a variant is added here, that
/// section is what changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RebuildReason {
    /// No `.serat/index.db`: a first open, or the user deleted it (US-07).
    NoIndex,
    /// `PRAGMA user_version` is not the version this build writes. There is no
    /// migration path and never will be (ADR-0002); this is the whole of it.
    ///
    /// Named for the *index* rather than the schema, deliberately. The stamp is
    /// bumped when the DDL changes **or** when the indexer starts extracting
    /// something different from unchanged input, and a user told their "schema
    /// changed" when their parser improved has been told the wrong thing. There
    /// is no second variant for the derivation case: the check cannot tell the
    /// two apart from one number, and the sentence a user needs is the same for
    /// both. The distinction that matters is this variant against `Corrupt`
    /// (F-134, F-175).
    IndexVersion,
    /// `index_meta.state` is not `'ready'`: a previous rebuild did not commit.
    Interrupted,
    /// `index_meta.vault_root` names a different vault. The folder moved, or a
    /// `.serat/` directory was copied between vaults.
    VaultMoved,
    /// SQLite reported corruption, or `count(*) FROM notes` disagreed with
    /// `index_meta.note_count`, or an FTS integrity check failed. Raised at open
    /// or at any point in the session, from the one classifier of §3.4.
    Corrupt,
    /// The user asked, from the command palette.
    UserRequested,
}

// ============================================================================
// Errors
// ============================================================================

/// The only error type that crosses the boundary.
///
/// A broken index is a *state* — `IndexState::Rebuilding` or
/// `IndexState::Unavailable` — and not a failed command: the P0 and P1 commands
/// report it as [`IndexRead::NotReady`]. The exception is `query`, whose refusals
/// are all errors, `IpcError::IndexUnavailable` among them (it carries the state).
/// The variants from `SqCompile` on are `query`'s alone.
///
/// `serat-app` builds these from `serat_core::VaultError` by an exhaustive
/// match. The mapping is total and is part of the contract:
///
/// | `VaultError`        | `IpcError`                                    |
/// |---------------------|-----------------------------------------------|
/// | `PathEscapesVault`  | `IpcError::PathEscapesVault`                |
/// | `InvalidPath`       | `IpcError::PathEscapesVault`                |
/// | `NotFound`          | `IpcError::NotFound`                        |
/// | `MalformedHash`     | `IpcError::MalformedHash`                   |
/// | `Io`                | `IpcError::Io`                              |
/// | `AtomicWriteFailed` | `IpcError::Io`                              |
/// | `Watcher`           | never reaches a command; reported as status   |
/// | `MalformedPatch`    | `IpcError::InvalidPatch`                    |
/// | `LineEndingsWouldFuse` | `IpcError::LineEndingsWouldFuse`         |
///
/// The last two rows are task #33's patch path in serat-vault (ADR-0016 §2,
/// merged at `5be43ed`), mapped in `crates/serat-app/src/error.rs`.
///
/// `serat_core::ParseError::NotUtf8` maps to `IpcError::NotUtf8`. The two
/// variants with no counterpart in the core taxonomy — `IpcError::NotWritable`
/// and `IpcError::StaleHash` — are boundary rules (3 and 4), which is exactly
/// where they belong: the core refuses nothing on the grounds of a file
/// extension, and the stale guard is a decision about a user's intent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum IpcError {
    /// The chosen root does not exist, is not a directory, or is not readable.
    VaultNotFound {
        /// The path as given.
        path: String,
    },

    /// The path was absolute, contained `..`, or resolved outside the vault
    /// root. Refused before any filesystem call (rule 2).
    PathEscapesVault {
        /// The offending path, as given.
        path: String,
    },

    /// The file is stored online only and was not downloaded (ADR-0018). Only the
    /// `hydrate` command, a save, or a reconciliation of an open note that
    /// changed remotely downloads.
    NotLocal {
        /// Vault-relative path.
        path: String,
    },

    /// Another vault was not opened, because the editor did not confirm that everything
    /// typed in the open one is saved: it said no, did not say, gave no answer in time,
    /// or could not be asked. The open vault is untouched (task #390, NFR-REL-01).
    VaultNotClosed,

    /// No such file in the vault.
    NotFound {
        /// Vault-relative path.
        path: String,
    },

    /// The write target is not a `.md` file (FR-BIN-19, threat T-06). Binaries
    /// are read, extracted, annotated and queried — never rewritten.
    NotWritable {
        /// Vault-relative path of the refused target.
        path: String,
    },

    /// The file is not valid UTF-8. Deliberately not a lossy read.
    NotUtf8 {
        /// Vault-relative path.
        path: String,
    },

    /// `base_hash` was not 64 hex digits. A client bug, and deliberately not a
    /// `IpcError::StaleHash`: routing it there would send the front end down
    /// the re-read-and-offer-the-choice path of §9.1 and show the user a
    /// conflict with another writer that never happened.
    MalformedHash {
        /// The text that failed to parse.
        value: String,
    },

    /// The optimistic lock failed: the file changed since `base_hash` was read.
    /// Expected rather than exceptional, and it carries the current hash so the
    /// caller can re-read and offer the choice in place (§9.1).
    StaleHash {
        /// Vault-relative path.
        path: String,
        /// The hash the file has now, lowercase hex.
        current_hash: String,
    },

    /// A `save_patch` whose ranges are out of order, overlapping, or outside the
    /// base's lines or columns (P1, ADR-0016). A client bug, never a conflict:
    /// the file is untouched.
    InvalidPatch {
        /// Vault-relative path.
        path: String,
        /// What was wrong, for the log.
        message: String,
    },

    /// A `save_patch` that is well formed but would delete the bytes between a
    /// lone `\r` and a `\n` in a mixed-ending note, so the two would fuse into
    /// one `\r\n` and swallow a line (P1, ADR-0016 §2). **Not a client bug,
    /// and not a conflict**: the edit is one the user can legitimately make, and
    /// the only byte-preserving outcome is to refuse it. The file is untouched
    /// and the buffer stays dirty. The front end shows a clear, user-facing
    /// error naming the line: the note mixes line-ending styles there, and the
    /// user can edit that line differently or normalise the note's endings in
    /// another tool. A save that is refused this way is never retried
    /// automatically, because it would be refused again.
    LineEndingsWouldFuse {
        /// Vault-relative path.
        path: String,
        /// 0-based line, in base coordinates, of the `\r` that would fuse.
        line: u32,
    },

    /// The operating system refused.
    Io {
        /// Vault-relative path, or the best available description of the target.
        path: String,
        /// The operating system's message, for the user.
        message: String,
        // RULED, NOT BUILT (task #399; NFR-REL-01, FR-VLT-04; architecture.md 3.4, *When the
        // vault folder goes away while the vault is open*, rules 5 and 6):
        //
        //     /// Set only where the page has words of its own for the cause. Absent for every
        //     /// other error, a full disk for example, which keeps its own words. The page
        //     /// goes by this field and never by the text of `message`.
        //     #[serde(default, skip_serializing_if = "Option::is_none")]
        //     #[ts(optional)]
        //     cause: Option<IoCause>,
        //
        // with, in snake_case on the wire:
        //
        //     pub enum IoCause {
        //         /// There is no folder at the vault's path.
        //         VaultFolderMissing,
        //         /// There is one, and Serat cannot tell that it is this vault.
        //         VaultFolderNotRecognised,
        //         /// `accept_vault_folder` only (second cut): no open note that was in the
        //         /// vault, so nothing to check the folder with. Nothing was done.
        //         NoNoteToCheck,
        //     }
    },

    /// `read_asset_range` only: the asset changed since the load began.
    /// `ReadAssetRangeArgs::if_match` no longer equals the opened handle's
    /// validator, and no bytes were served. The PDF transport reloads from
    /// `asset_info` and shows the 4 s "changed on disk" notice (ADR-0017
    /// Amendment 1, task #94).
    ///
    /// A separate variant rather than `StaleHash`, deliberately: `StaleHash`
    /// carries a BLAKE3 content hash that note code adopts as a base, and an
    /// asset validator is not one. A handler written for notes must never see
    /// this value in a field it treats as a hash.
    ///
    /// Implemented by task #98: `read_asset_range` returns it.
    AssetChanged {
        /// Vault-relative path.
        path: String,
        /// The asset's current validator, in `AssetInfo::etag`'s form. Opaque,
        /// compared for equality only.
        validator: String,
    },

    // -- `query` (task #285) ---------------------------------------------------
    /// The query did not compile; nothing ran (FR-STR-07).
    SqCompile {
        /// Every error found, at least one.
        diagnostics: Vec<QueryDiagnostic>,
    },

    /// A type the query consulted is still being re-coerced (ADR-0021 Amendment 1
    /// §4). Nothing ran. Run it again at the next `index://changed`.
    TypesUpdating {
        /// For a person; not normative.
        message: String,
    },

    /// Not run: the estimate of its work is over the engine's refusal tier, 5
    /// million index lookups (ADR-0022, lowering.md §8).
    Expensive {
        /// The estimate, in index lookups.
        #[ts(type = "number")]
        estimate: u64,
    },

    /// The index cannot answer: it is not `Ready`, or reading it failed.
    IndexUnavailable {
        /// What the index is doing.
        state: IndexState,
    },
}

// ============================================================================
// P2: the query command (task #285)
// ============================================================================

/// Arguments to `query`.
///
/// `query(args: QueryArgs) -> Result<QueryAnswer, IpcError>`
///
/// Serves FR-STR-06..09, FR-VIW-01 (read path), NFR-PRF-05, US-11, US-12. One SQ
/// statement, compiled and run in one read snapshot off the webview thread
/// (ADR-0010, C-03). The answer is not refreshed by Rust: a view runs it again on
/// `index://changed`. Errors: `SqCompile`, `TypesUpdating`, `Expensive`,
/// `IndexUnavailable`, plus `PathEscapesVault` (a bad `this_path`) and
/// `VaultNotFound` (no vault open).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryArgs {
    /// The SQ text.
    pub text: String,
    /// The note that holds the query, for `this`. `null` where no note does.
    pub this_path: Option<String>,
    /// The date `today` stands for, `YYYY-MM-DD`, for tests. Absent is the
    /// user's local date. Anything else is `SqCompile` with code `bad-date` and
    /// an empty range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub today: Option<String>,
}

/// The rows of a query that ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryAnswer {
    /// The selected columns, in order.
    pub columns: Vec<QueryColumn>,
    /// At most 500 rows.
    pub rows: Vec<QueryRow>,
    /// How the query asks to be shown.
    pub view: QueryView,
    /// The engine's cap cut the result.
    pub truncated: bool,
    /// The rows are good; the user should be told these too.
    pub warnings: Vec<QueryWarning>,
}

/// One selected column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryColumn {
    /// The text after `as`, or the expression as written. Not unique.
    pub name: String,
    /// What the values are.
    pub kind: QueryColumnKind,
}

/// The kind of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum QueryColumnKind {
    /// Text.
    Text,
    /// Number.
    Num,
    /// A date as written, possibly with a time.
    Date,
    /// Boolean.
    Bool,
    /// A list in one cell.
    List,
    /// An undeclared field: the literal as written.
    Any,
}

/// How the rows are to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryView {
    /// `as table` (the default), `list`, `board`, `calendar` or `gallery`.
    pub kind: QueryViewKind,
    /// Each row's `group` holds its group key.
    pub grouped: bool,
    /// Each row's `date` holds its calendar date.
    pub dated: bool,
}

/// The view a query names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum QueryViewKind {
    /// The default.
    Table,
    /// `as list`.
    List,
    /// `as board`.
    Board,
    /// `as calendar`.
    Calendar,
    /// `as gallery`.
    Gallery,
}

/// One row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryRow {
    /// The note the row comes from. `null` after a `group by` clause.
    pub source: Option<QueryRowSource>,
    /// On task rows only.
    #[ts(type = "number | null")]
    pub task_id: Option<i64>,
    /// The view's group key; `null` when `view.grouped` is false or the row has no value.
    pub group: QueryValue,
    /// The calendar date; `null` when `view.dated` is false or the row has none.
    pub date: QueryValue,
    /// One per column.
    pub cells: Vec<QueryCell>,
}

/// The note a row comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryRowSource {
    /// Vault-relative path to show and open: the asset's own, where there is one.
    pub path: String,
    /// False for an asset with no sidecar, which is never written (FR-BIN-19).
    pub patchable: bool,
}

/// One cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryCell {
    /// The value, of the column's kind. `null` is missing.
    pub value: QueryValue,
    /// What a write-back would name (lowering.md §6). `null` for a cell with no
    /// single field behind it: a list, attribute, let, rollup, a task's `due`,
    /// `owner` or `est`, or anything after a `group by`.
    pub anchor: Option<CellAnchor>,
}

/// A value. JSON `null`, a string, a number, a boolean or an array of these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
#[ts(export)]
pub enum QueryValue {
    /// Missing.
    Null,
    /// Text, or a date as written.
    Text(String),
    /// A number.
    Num(f64),
    /// A boolean.
    Bool(bool),
    /// A list cell.
    List(Vec<QueryValue>),
}

/// The anchor of an editable cell: (note id, field id, base hash). The cell is
/// read-only if `count` is above 1 or the row's source is not `patchable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CellAnchor {
    /// The note whose bytes a write would change: the sidecar, for an asset.
    #[ts(type = "number")]
    pub note_id: i64,
    /// That note's hash as the index held it when the row was read, lowercase hex
    /// (FR-VIW-07). Not a fresh hash of the file on disk, which may be newer: a
    /// write compares the two.
    pub base_hash: String,
    /// The field's row; `null` if the note does not have the field.
    #[ts(type = "number | null")]
    pub field_id: Option<i64>,
    /// The literal as written. Show it when `value` is `null` and this is not: the
    /// value did not coerce.
    pub raw: Option<String>,
    /// How often the note has the key outside task lines.
    pub count: u32,
}

/// Something to tell the user about a query that ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "code")]
#[ts(export)]
pub enum QueryWarning {
    /// The estimate is over the warning tier; the query ran. The view shows the
    /// estimate (ADR-0022 Amendment 1).
    #[serde(rename = "expensive")]
    Expensive {
        /// The estimate, in index lookups.
        #[ts(type = "number")]
        estimate: u64,
    },
    /// These `[[link]]` targets name no note, so they matched nothing.
    #[serde(rename = "unresolved-link")]
    UnresolvedLink {
        /// The targets as written.
        targets: Vec<String>,
    },
    /// A warning of the compiler: `undeclared-field`, `kind-conflict`,
    /// `unknown-value`.
    #[serde(rename = "compiler")]
    Compiler {
        /// Its code, place and message.
        diagnostic: QueryDiagnostic,
    },
}

/// One compiler error or warning (FR-STR-07).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QueryDiagnostic {
    /// serat-sq's code, as the grammar files spell it: `syntax-error`, ...
    pub code: String,
    /// For a person; not normative.
    pub message: String,
    /// Start of the offending text, in UTF-8 bytes of `QueryArgs::text`.
    pub byte_start: u32,
    /// End of it (exclusive), in bytes.
    pub byte_end: u32,
    /// The same range in UTF-16 code units, for the editor to mark.
    pub span: Span,
}

// ============================================================================
// P2: declared types (tasks #365, #370; architecture.md §5.6)
// ============================================================================
//
// **No name is ever cut.** A type or field name here is whole, so it can be used as a
// key; an item whose name does not fit is left out. Only a value in a warning and a
// type note's problem are cut, and neither is a key.
//
// A "character" here is a Unicode scalar value (Rust's `char`), not a UTF-16 unit, a
// byte or a grapheme. In TypeScript, count what `for (const c of text)` yields, not
// `text.length`.

/// `type_registry() -> Result<IndexRead<TypeRegistry>, IpcError>`
///
/// Serves FR-EDT-05, FR-STR-01, FR-STR-02, and the cell editors of FR-VIW-05 and
/// FR-VIW-08. The declarations in force (ADR-0021), for completion, underlines and
/// cell editors. The note's own type is not in it: the editor reads that from its
/// buffer. Fixed statements only (C-03), no file is read.
///
/// **Refresh:** on vault open, on `index://status` becoming ready, and on
/// `index://changed`; one request in flight, and changes that arrive meanwhile give
/// one more. Redraw only if the answer differs. A declaration is here as soon as its
/// type note is indexed, also while its notes are still being re-coerced.
///
/// Error: `VaultNotFound` (no vault open).
pub const TYPE_REGISTRY_COMMAND: &str = "type_registry";

/// The declarations in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TypeRegistry {
    /// By name, in byte order. A name whose type notes have no readable `fields` list is
    /// not here, nor is one that `truncated` is about. One whose entries are all refused
    /// is here, with no fields (ADR-0021).
    pub types: Vec<TypeDeclaration>,
    /// At least one type was left out, because the answer holds at most 256 KiB. Types
    /// are taken in the order of `types`; one that does not fit in what is left is
    /// skipped, whatever its size, and a later one that fits is still here. A type is
    /// here whole or not at all. One that is left out is treated as undeclared; the
    /// core still enforces it on a write.
    ///
    /// Counted are the UTF-8 bytes of names, values and defaults, plus 64 for each type
    /// and each field and 8 for each value and each default item, so that empty strings
    /// are bounded too.
    pub truncated: bool,
}

/// One declared type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TypeDeclaration {
    /// Compared exactly with a note's `type`.
    pub name: String,
    /// In the order of the type note, which is the field order (FR-VIW-08).
    pub fields: Vec<TypeField>,
}

/// One declared field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TypeField {
    /// The key, compared exactly.
    pub name: String,
    /// The kind of the value, or of each item of a list.
    pub kind: DeclaredKind,
    /// Declared `list`.
    pub list: bool,
    /// A note without it is reported.
    pub required: bool,
    /// The enumeration, in declared order; `null` if there is none, never empty.
    pub values: Option<Vec<String>>,
    /// Used only when Serat creates the field; `null` if there is none. One item for a
    /// scalar.
    pub default: Option<Vec<String>>,
}

/// The kind a type note declares. "List" is `TypeField::list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DeclaredKind {
    /// Text.
    Text,
    /// A number.
    Number,
    /// A date, possibly with a time.
    Date,
    /// `true` or `false`.
    Boolean,
}

/// `note_warnings(args: NotePathArgs) -> Result<IndexRead<Option<NoteWarnings>>, IpcError>`
///
/// Serves FR-STR-01, FR-STR-02, US-09. What the note's type says is wrong with it, as
/// the note was last indexed: never about unsaved text. Read in one snapshot with
/// fixed statements (C-03); no file is read. `null` when the index has not read the
/// note: it is new, or stored online only. It is a command of its own because
/// `read_file` never waits for the index and so cannot carry an index answer.
///
/// **Refresh:** when a note is opened, on `index://status` becoming ready, and on
/// `index://changed`; one request in flight, and changes that arrive meanwhile give
/// one more. Drop an answer for a note that is no longer shown. Never awaited by
/// typing.
///
/// Errors: `PathEscapesVault`, `VaultNotFound` (no vault open).
pub const NOTE_WARNINGS_COMMAND: &str = "note_warnings";

/// What the index knows against one note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NoteWarnings {
    /// The note's hash as indexed, lowercase hex. If it is not the buffer's base hash,
    /// the answer is about an older save.
    pub indexed_hash: String,
    /// The note's `type` as indexed, whole: it is here once, and the note holds it.
    pub type_name: Option<String>,
    /// Whether the note was checked. **No warnings means "nothing found" only for
    /// `checked`**, and never that the note is valid: a property the index could not
    /// read (a list of unquoted `[[Link]]`, a nested map) gives none of its own yet
    /// (`TypeCheck::Checked`).
    pub check: TypeCheck,
    /// In declared field order; at most 200, and at most 256 KiB. Counted are the UTF-8
    /// bytes of each warning's strings, a value as cut, plus 64 for each warning. The
    /// list stops before the first warning that does not fit, so it can be shorter than
    /// 200, or empty, while `total` is not 0. Only very long names do that.
    pub warnings: Vec<TypeWarning>,
    /// How many there are, exactly, also when `warnings` stopped.
    pub total: u32,
}

/// Whether, and against what, a note was checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TypeCheck {
    /// It has no `type`, or no declaration of that name is in force. Not an error
    /// (ADR-0021 decision 2). `warnings` can hold one `type_case`.
    Undeclared,
    /// Checked against the declaration in force. A frontmatter value the index could
    /// not read, or only in part, is `unreadable`. One thing gives no warning: an entry
    /// the type note declares wrongly is not checked, and only the type note says so
    /// (`type_note`).
    Checked,
    /// The type's notes are being re-coerced, so `warnings` is empty and says nothing.
    /// Ask again on `index://changed`.
    Updating,
    /// The note is a type note, and is not checked against a type itself.
    TypeNote {
        /// What the index refused or noted in it, in the core's words, for display; at
        /// most 200, each cut to 500 characters. Empty when it is good.
        problems: Vec<String>,
    },
}

/// Why a frontmatter value was not read as written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RefusalReason {
    /// A list item that is a map or a list, a list item at another indent, or a map
    /// below its key.
    Nested,
    /// An unquoted `[[Link]]` as a list item.
    UnquotedLink,
    /// A block text, `|` or `>`.
    BlockText,
    /// A value that continues below its key's line, or a `[` or `{` not closed on its
    /// line.
    Continued,
    /// A quote that never closes.
    Quote,
    /// An anchor, alias or tag below its key, or `key:value` or a quoted key with no
    /// space.
    Syntax,
}

/// One thing a note's type says is wrong with it. Fields on task lines are never
/// looked at (ADR-0021 Amendment 1 §1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TypeWarning {
    /// The value is not of the declared kind. It is indexed as text.
    NotCoercible {
        /// The key.
        field: String,
        /// The literal as written, cut to 256 characters (Unicode scalar values, not
        /// UTF-16 units). To find it in the buffer, compare with the buffer's literal
        /// cut the same way.
        value: String,
        /// What the type declares.
        expected: DeclaredKind,
    },
    /// A required field the note does not have. One written and not read is
    /// `unreadable` instead.
    Missing {
        /// The key.
        field: String,
    },
    /// The value is not in the enumeration.
    NotInValues {
        /// The key.
        field: String,
        /// As in `not_coercible`.
        value: String,
    },
    /// A scalar field with more than one value.
    SeveralValues {
        /// The key.
        field: String,
        /// How many the note has.
        count: u32,
    },
    /// The frontmatter has a value for the key that could not be read, or only in
    /// part. The key has no property from it. For a field the type declares, this
    /// stands in place of `missing`; for `type`, the note is not checked at all.
    Unreadable {
        /// The key.
        field: String,
        /// Why.
        reason: RefusalReason,
    },
    /// No type has the note's `type` as its name, but one differs only in case.
    TypeCase {
        /// The note's `type`.
        written: String,
        /// The declared name.
        declared: String,
    },
}

// ============================================================================
// P1 (task #7)
// ============================================================================
//
// Every command below is scoped to the open vault, like the P0 ones. Each one
// that reads the index returns `IndexRead::NotReady` rather than waiting (rule
// 1). Integer fields that are 64-bit carry `#[ts(type = "number")]` (rule 5).
// Positions in a note are ADR-0016's `Pos`: 0-based line, UTF-16 column.

// ---------------------------------------------------------------------------
// Shared
// ---------------------------------------------------------------------------

/// The answer of any command that reads the index. Rule 1: no command waits for
/// the index; one that needs it says what the index is doing instead.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum IndexRead<T> {
    /// The index is `Ready` and this is its answer.
    Ready {
        /// The answer.
        value: T,
    },
    /// The index is not `Ready`. Render the state; retry on `index://status`.
    NotReady {
        /// What the index is doing.
        state: IndexState,
    },
}

/// A position in a note: ADR-0016's one coordinate system. `line` is 0-based;
/// `col` counts UTF-16 code units within the line (CodeMirror's unit). Lines
/// split on `\r\n`, `\n` and a lone `\r`, exactly as CodeMirror splits them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Pos {
    /// 0-based line.
    pub line: u32,
    /// UTF-16 code units from the start of the line.
    pub col: u32,
}

/// One replacement, in the coordinates of a named base. Used in both
/// directions: a save sends them (`SavePatchArgs`), an external change
/// receives them (`ExternalChange::Changed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Patch {
    /// Start of the replaced range, in base coordinates.
    pub from: Pos,
    /// End of the replaced range (exclusive), in base coordinates.
    pub to: Pos,
    /// Replacement text. A `\n` in it is written as the note's own line ending
    /// (ADR-0016 §2 step 3); the front end never writes `\r`.
    pub insert: String,
}

/// A half-open range of UTF-16 code units in a string, for highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Span {
    /// First code unit.
    pub start: u32,
    /// One past the last code unit.
    pub end: u32,
}

// ---------------------------------------------------------------------------
// Choosing a vault (T-08)
// ---------------------------------------------------------------------------

/// `choose_vault() -> Result<Option<VaultOpened>, IpcError>`
///
/// Serves FR-VLT-01. Opens the operating system's folder picker from Rust and,
/// if the user picks a folder, opens it exactly as `open_vault` does; `None` if
/// the user cancelled. **Takes no path**, which is the point: `open_vault`
/// moves the boundary T-07 guards and stays withheld from the webview
/// (ADR-0012), and this command moves it only to where the user pointed in a
/// native dialog. The FR-VLT-01 clock (ADR-0015 §3) starts when it returns.
pub const CHOOSE_VAULT_COMMAND: &str = "choose_vault";

/// `open_last_vault() -> Result<Option<VaultOpened>, IpcError>`
///
/// Serves FR-VLT-01, NFR-USE-02 (US-01; task #464). *Try again* on the start
/// screen: looks at the remembered folder exactly as launch does and, if launch would open
/// it, opens it as `choose_vault` opens a picked one, `vault://opened` included. **Takes no
/// arguments**: the path is the one in the settings, never the webview's (ADR-0012).
///
/// `Ok(None)` means that this call opened nothing and changed nothing:
///
/// * the folder is still empty or cannot be found, or nothing is remembered;
/// * **a vault has been opened since the process started**, whichever it is and even if it
///   is closed again: this command never switches. The front end has an open vault from
///   [`VAULT_OPENED_EVENT`], so it says "still empty" only if it still has no vault;
/// * the window is closing.
///
/// `Err` is as for `choose_vault`, and the event can precede it. `VaultNotClosed` does not
/// occur, since no vault is open, nor does `VaultNotFound`, which is `Ok(None)` here.
pub const OPEN_LAST_VAULT_COMMAND: &str = "open_last_vault";

/// `launch_result() -> Result<LaunchEnd, IpcError>`
///
/// Serves NFR-PRF-01, FR-VLT-01, NFR-USE-02 (US-01; task #468; **not built**). Waits, off the
/// webview's thread, until the open at launch has ended, and says how. Asked only if
/// `BootInfo::opening` is there, once on every page load, after the page listens to
/// [`VAULT_OPENED_EVENT`]. **Takes no arguments** (ADR-0012).
///
/// The answer is worked out when it is given: once another vault has been announced it is
/// `overtaken`, at once, even if the launch folder is still silent. So it is right after a
/// reload too. `Err` means only that the wait itself failed.
pub const LAUNCH_RESULT_COMMAND: &str = "launch_result";

/// Arguments to `create_folder`.
///
/// `create_folder(args: CreateFolderArgs) -> Result<FolderCreated, IpcError>`
///
/// Serves FR-VLT-11 (US-41), the folder half. A note is created through
/// `write_file` with `base_hash: None`. A folder has no content, so it does not
/// go through `write_file`: ADR-0016 restricts that command to creating notes, and
/// creating a placeholder file to make a folder exist would write something the
/// user did not ask for (goal 1).
///
/// The T-07 boundary is the same as every other command that takes a path:
/// - `path` becomes a `VaultPath` under task #34's rules, or it is refused as
///   `IpcError::PathEscapesVault`;
/// - it is resolved through `Vault::resolve`, which refuses a symlink component;
/// - **a path that is, or is inside, an ignored directory** (`.serat/`,
///   `.obsidian/`, `.git/`, ...), **compared case-insensitively**, is refused as
///   `IpcError::NotWritable`. On macOS and Windows `.Obsidian/x` lands in
///   `.obsidian/`, so an exact comparison would let it through. NFR-CMP-01 keeps
///   `.obsidian/` untouched, and `.serat/` is the index's;
/// - **after `create_dir`, the new directory is canonicalised and must
///   `starts_with` the canonical root.** If it does not, it is removed with
///   `remove_dir` and the call returns `IpcError::PathEscapesVault`. Between the
///   resolve and the `create_dir`, a parent could be swapped for a symlink, and
///   the directory would then land outside the vault (NFR-SEC-06). This check
///   closes that window, except that an empty directory can exist outside the
///   vault for the moment before it is removed. That residue is stated rather
///   than hidden. **The `AlreadyExists` branch checks containment too** and
///   returns `IpcError::PathEscapesVault` if it fails, **but it never removes
///   anything**. `remove_dir` runs only on a directory this call created. If a
///   parent was swapped for a symlink to a place that already holds an empty
///   directory of that name, that directory is not Serat's to delete (goal 1).
///   serat-app's hostile suite swaps a parent for a symlink between resolve and
///   create, in two cases. (a) The target name is absent outside: the test
///   asserts the refusal and the removal. (b) An empty directory of that name
///   already exists outside: the test asserts `PathEscapesVault` and that the
///   outside directory still exists afterwards.
///
/// It creates exactly one directory. **The parent must already exist**
/// (`IpcError::NotFound` otherwise), so a typo cannot create a chain of
/// folders. It writes no file content. **It is idempotent**: an existing
/// directory at `path` returns `created: false` and changes nothing. A file
/// already at `path` is `IpcError::Io`. The front end picks a unique name
/// first, as it does for notes, and **compares names case-insensitively** when
/// it does, because macOS and Windows file systems do. The tree shows the new folder through
/// ADR-0015's live `Upsert` from the watcher, with no rebuild, and it is an empty
/// folder (FR-VLT-01's gated mark does not count it). The index is not
/// touched, because the index has no rows for folders. Granted to `main` in the
/// ACL (ADR-0012).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateFolderArgs {
    /// Vault-relative, `/`-separated path of the folder to create.
    pub path: String,
}

/// The command name for [`CreateFolderArgs`].
pub const CREATE_FOLDER_COMMAND: &str = "create_folder";

/// A `create_folder` that succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FolderCreated {
    /// `false` when the directory already existed and nothing was done.
    pub created: bool,
}

// ---------------------------------------------------------------------------
// File tree (ADR-0015, §3.5) — streaming
// ---------------------------------------------------------------------------

/// `open_tree(on_message: Channel<TreeMessage>) -> Result<(), IpcError>`
///
/// Serves FR-VLT-01, FR-VLT-04, FR-VLT-08, FR-BIN-03. Starts delivering the
/// open vault's tree on a Tauri `ipc::Channel`: ordered and lossless, bound to
/// this session, **never** the throttled event bus (a listing is data, not an
/// invalidation — §3.4). Returns immediately. Calling it again (a reload)
/// replaces the channel and re-sends the whole tree from the root.
///
/// Message order: the root `Listing` alone first, then further `Listing`s
/// breadth-first, then `Complete`; afterwards any mix of `Upsert`, `Remove`,
/// differing catch-up `Listing`s and, once, `WalkSettled`.
///
/// **Two ordering obligations on Rust (ADR-0015 §1), which the front end relies
/// on.** (1) Any `Listing` sent after a `Remove` already reflects that `Remove`.
/// (2) Any `Upsert` into a directory whose `Listing` has not been sent yet is
/// superseded by that `Listing`. So the front end treats a `Remove` for a
/// directory it has no listing for as a no-op. serat-app and serat-vault keep
/// both, and task #13 tests both in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TreeMessage {
    /// The complete, final-order contents of one directory. Replaces any
    /// earlier listing for `dir`. The front end never sorts.
    Listing {
        /// Vault-relative directory; `""` is the root.
        dir: String,
        /// Display order: directories first, then files, case-folded by name.
        entries: Vec<TreeEntry>,
    },
    /// One entry created (or the new name of a rename). Insert after `after`.
    Upsert {
        /// Parent directory.
        dir: String,
        /// The entry. Replaces an existing entry of the same name.
        entry: TreeEntry,
        /// The sibling this entry follows; `None` = first in `dir`. Decided in
        /// Rust so the front end never compares names.
        after: Option<String>,
    },
    /// One entry deleted (or the old name of a rename). Removing a directory
    /// removes its whole subtree from the model.
    Remove {
        /// Parent directory.
        dir: String,
        /// Entry name.
        name: String,
    },
    /// The initial population is complete. The front end stamps
    /// `TreeMark::Complete` after painting it.
    Complete {
        /// File entries delivered — every file the ignore rules admit. The
        /// budget job compares it with the vault manifest (ADR-0015 §3).
        entries: u32,
        /// Which source populated the tree.
        source: TreeSource,
    },
    /// The authoritative walk has finished: every catch-up listing and every
    /// empty folder has been sent. Reported, never gated (ADR-0015 §3).
    WalkSettled {
        /// Empty folders the walk added after `Complete`.
        empty_folders: u32,
    },
}

/// One entry in a directory listing. Deliberately no size or mtime: the tree
/// shows neither, and an entry carrying them would change on every save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TreeEntry {
    /// File or directory name, no path.
    pub name: String,
    /// What it is.
    pub kind: TreeEntryKind,
    /// `true` when this asset has a sidecar note (`<name>.md`, ADR-0005) that
    /// is folded into this entry and not listed separately (FR-BIN-03). Always
    /// `false` for notes and directories.
    pub sidecar: bool,
    /// `Some(false)`: a file stored online only. Absent otherwise, including before
    /// anything has looked (ADR-0018 items 2 and 10); absent draws nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub local: Option<bool>,
}

/// Kind of a tree entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TreeEntryKind {
    /// A Markdown note.
    Note,
    /// Any other file (FR-VLT-08).
    Asset,
    /// A directory.
    Dir,
}

/// Which source produced the initial population.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TreeSource {
    /// One read of the `Ready` index.
    Index,
    /// The breadth-first streaming walk.
    Walk,
}

/// Arguments to `mark_tree`.
///
/// `mark_tree(args: MarkTreeArgs) -> ()`
///
/// The front end's two FR-VLT-01 marks (ADR-0015 §3), stamped on the Rust
/// monotonic clock like `mark_first_paint`: after the tree component's
/// post-flush watcher for the commit, on the second `requestAnimationFrame`.
/// `FirstScreen` is also NFR-PRF-01's tree precondition (ADR-0015 §5).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MarkTreeArgs {
    /// Which mark.
    pub mark: TreeMark,
    /// File entries the front-end model holds at this mark; the budget job
    /// checks it against the manifest at `Complete`.
    pub entries_in_model: u32,
    /// `root_applied`, with [`TreeMark::FirstScreen`]: the page's `performance.now()` when
    /// the root listing's rows were in the page. Only the startup trace reads it (task
    /// #219, architecture §3.4); it is placed on the trace's clock with
    /// [`PaintPoints::time_origin_ms`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root_applied_ms: Option<f64>,
    /// `tree_sent`: the page's `performance.now()` as this call is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sent_ms: Option<f64>,
}

/// The page's points of a start, sent as further arguments of `mark_first_paint`, beside
/// its paint evidence (task #219, architecture §3.4; NFR-PRF-01). All optional: they only
/// split two terms of the startup trace, and the call is the same without them. Every
/// value but `time_origin_ms` is the page's `performance.now()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct PaintPoints {
    /// `performance.timeOrigin`, milliseconds since the Unix epoch: the `navigation` point.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub time_origin_ms: Option<f64>,
    /// `entry_run`: the first statement of our code.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub entry_run_ms: Option<f64>,
    /// `modules_run`: all modules have run.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub modules_run_ms: Option<f64>,
    /// `mounted`: `mount()` has returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mounted_ms: Option<f64>,
    /// `frame_1`: the clock as the first frame callback of this attempt runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub frame1_ms: Option<f64>,
    /// `frame_2`: the clock as the second runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub frame2_ms: Option<f64>,
    /// `paint_sent`: the clock as this attempt is sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paint_sent_ms: Option<f64>,
}

/// The two tree marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TreeMark {
    /// Root listing applied and painted.
    FirstScreen,
    /// `TreeMessage::Complete` applied and painted.
    Complete,
}

/// Event `tree://status`: the tree stream gave up. Emitted once when the session
/// was replaced `MAX_RESTARTS` times and kept dying (a panic in the stream's
/// sink), after which the tree no longer updates. The front end shows "file tree
/// stopped updating; reopen the vault"; calling `open_tree` again starts afresh.
/// Not a `TreeMessage`: the stream it would travel on is the thing that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TreeStatus {
    /// Session scope; discard if it is not the open vault.
    pub vault_id: String,
    /// `true` once the stream has stopped for good.
    pub stopped: bool,
}

/// The tree-status event name.
pub const TREE_STATUS_EVENT: &str = "tree://status";

// ---------------------------------------------------------------------------
// Editor buffers (ADR-0016, §3.3)
// ---------------------------------------------------------------------------

/// Arguments to `note_opened`, `note_closed` and `request_external_diff`.
///
/// `note_opened(args: NoteBufferArgs) -> Result<(), IpcError>`
/// `note_closed(args: NoteBufferArgs) -> ()`
/// `request_external_diff(args: NoteBufferArgs) -> Result<Option<ExternalChange>, IpcError>`
///
/// Serves FR-VLT-05, FR-NAV-01. `note_opened` tells `serat-app` that an editor
/// pane holds this note at this base, so it keeps the base bytes and emits
/// `note://external-change` for it (ADR-0016 §3); it also records one open in
/// `.serat/history.json` for the switcher's frecency (§9.2). It is called for a
/// note opened in an editor pane **only** — never for an embed, a preview or a
/// search snippet. `note_closed` releases the base.
///
/// `request_external_diff` is ADR-0016 §2's recovery path: the front end
/// dropped an `ExternalChange` whose `base_hash` did not match, or a save came
/// back `StaleHash` (which **always** calls it). `serat-app` diffs
/// `base_hash`'s bytes against the disk as it is now; `None` means the disk
/// equals the base. When `serat-app` no longer holds the bytes for
/// `base_hash`, the answer is `IpcError::StaleHash` with the current disk hash
/// — never a guessed diff — and the front end takes the conflict path
/// (ADR-0016 §2, §4).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NoteBufferArgs {
    /// Vault-relative path.
    pub path: String,
    /// The hash of the text the buffer is based on (`FileContents::hash`, or
    /// the last `FileWritten::hash` / `ExternalChange::Changed::new_hash`).
    pub base_hash: String,
}

/// Arguments to `save_patch`.
///
/// `save_patch(args: SavePatchArgs) -> Result<FileWritten, IpcError>`
///
/// Serves FR-VLT-03, NFR-REL-01, C-04. The editor's only save (ADR-0016 §2):
/// patches in base coordinates, applied by serat-vault to the base bytes under
/// the hash lock, re-hashed immediately before the rename. Errors: `StaleHash`
/// (leave the buffer dirty, no blind retry — wait for or request the
/// `ExternalChange`), `InvalidPatch` (a client bug; the file is untouched),
/// `LineEndingsWouldFuse` (a deletion in a mixed-ending note would fuse a lone
/// `\r` with a `\n`; shown to the user, the file is untouched, never retried),
/// `NotWritable` (not Markdown, rule 3). On success `serat-app` moves its
/// recorded base for this note to the new hash.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SavePatchArgs {
    /// Vault-relative path of an existing Markdown note.
    pub path: String,
    /// The hash the patches are expressed against.
    pub base_hash: String,
    /// Ordered, non-overlapping patches in base coordinates. May be empty (a
    /// no-op that still checks the hash).
    pub patches: Vec<Patch>,
}

/// Arguments to `rebase_buffer`.
///
/// `rebase_buffer(args: RebaseBufferArgs) -> Result<Vec<Patch>, IpcError>`
///
/// ADR-0016 §4's *Keep mine*. Sent once, on that explicit action, with the
/// whole buffer text. `serat-app` checks that `disk_hash` is the file's current
/// hash (otherwise `StaleHash`), then serat-vault computes the edit script from
/// the disk text to `buffer` — the same function as `ExternalChange` — and it
/// returns those patches in **disk** coordinates. The front end then makes the
/// disk text its base and those patches its pending changes, so the next
/// `save_patch` turns the disk into exactly the buffer.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RebaseBufferArgs {
    /// Vault-relative path.
    pub path: String,
    /// The disk hash the user chose to keep their text over.
    pub disk_hash: String,
    /// The buffer's full text, as CodeMirror holds it.
    pub buffer: String,
}

/// Event `note://external-change`, and the answer of `request_external_diff`.
///
/// Emitted for a note some editor pane holds when the disk bytes no longer
/// equal its base (ADR-0016 §3). **Not throttled**, and **not ordered against
/// command responses**: the front end applies it only when `base_hash` equals
/// its current base, holds it while a save is in flight, and otherwise drops
/// it and calls `request_external_diff` (ADR-0016 §2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ExternalChange {
    /// The file changed on disk.
    Changed {
        /// Session scope; discard if it is not the open vault.
        vault_id: String,
        /// Vault-relative path.
        path: String,
        /// The base the edits are expressed against.
        base_hash: String,
        /// The disk hash after the edits; the new base once applied.
        new_hash: String,
        /// Minimal edit script, base coordinates, ordered. When `whole` is
        /// true it is one edit covering the whole document (§3.3 fallback).
        edits: Vec<Patch>,
        /// The diff exceeded half the file; position is not preserved.
        whole: bool,
    },
    /// The file was deleted on disk. Keep the buffer; saving recreates it via
    /// `write_file` with `base_hash: None`.
    Deleted {
        /// Session scope.
        vault_id: String,
        /// Vault-relative path.
        path: String,
    },
}

/// The external-change event name. Not throttled.
pub const EXTERNAL_CHANGE_EVENT: &str = "note://external-change";

// ---------------------------------------------------------------------------
// Invalidation (§3.1 step 6)
// ---------------------------------------------------------------------------

// ============================================================================
// Online-only files (ADR-0018 brief C; FR-VLT-12, US-43)
// ============================================================================

/// The most entries one `not_local_list` page holds; a larger `limit` is cut to it.
pub const NOT_LOCAL_LIST_MAX: u32 = 500;

/// `not_local_list(args: NotLocalListArgs) -> Result<IndexRead<NotLocalList>, IpcError>`
///
/// Serves FR-VLT-12 (its criterion that each online-only file is listed and counted)
/// and US-43. The list behind `IndexStatus::not_local`: the files
/// the index holds by path only, ordered by path in byte order. An index read, so it
/// answers `NotReady` until the index is `Ready`. Empty where the platform gives no
/// signal (Linux, A-09). Downloads nothing.
///
/// The answer is for the vault open at the time of the call; the caller drops it if the
/// vault id has changed since.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotLocalListArgs {
    /// Entries to skip.
    pub offset: u32,
    /// Entries wanted, at most [`NOT_LOCAL_LIST_MAX`].
    pub limit: u32,
}

/// One online-only file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotLocalEntry {
    /// Vault-relative path.
    pub path: String,
    /// Size from the file's stat.
    #[ts(type = "number")]
    pub size: u64,
    /// `note` or `asset`, never `dir`.
    pub kind: TreeEntryKind,
}

/// A page of the online-only files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotLocalList {
    /// Every online-only file, the number `IndexStatus::not_local` settles on. The
    /// status follows the index by a short delay, so the two can differ for that long.
    pub total: u32,
    /// The page asked for.
    pub entries: Vec<NotLocalEntry>,
}

// ============================================================================
// Notes Serat could not read (task #402; US-05, FR-NAV-01, FR-VLT-01;
// architecture.md 3.1.2 *Ruling (task #402)*)
// ============================================================================

/// The most entries one `unread_notes_list` page holds; a larger `limit` is cut to it.
pub const UNREAD_NOTES_LIST_MAX: u32 = 500;

/// `unread_notes_list(args: UnreadNotesListArgs) -> Result<IndexRead<UnreadNotesList>, IpcError>`
///
/// The list behind `IndexStatus::unread_notes`, ordered by path in byte order. An index
/// read, so it answers `NotReady` until the index is `Ready`. Reads no note. Two notes can
/// change places while the count stays the same, so an open list is asked for again on
/// `index://changed`, not only when the count moves.
///
/// The answer is for the vault open at the time of the call; the caller drops it if the
/// vault id has changed since.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnreadNotesListArgs {
    /// Entries to skip.
    pub offset: u32,
    /// Entries wanted, at most [`UNREAD_NOTES_LIST_MAX`].
    pub limit: u32,
}

/// Why a note's text is not in the index. Closed: a new reason is a new index version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum UnreadReason {
    /// The parser failed on the text.
    ParserFailed,
    /// The bytes are not UTF-8.
    NotUtf8,
    /// The disk refused: no permission, a lock or an I/O error (task #404). It may have
    /// ended since.
    NotReadable,
}

/// One note Serat could not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnreadNote {
    /// Vault-relative path.
    pub path: String,
    /// Why.
    pub reason: UnreadReason,
}

/// A page of the notes Serat could not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnreadNotesList {
    /// Every such note, from the same read as the page.
    pub total: u32,
    /// The page asked for.
    pub entries: Vec<UnreadNote>,
}

/// `hydrate(args: HydrateArgs) -> Result<Hydrated, IpcError>` and
/// `hydrate_cancel(args: HydrateArgs) -> Result<(), IpcError>`
///
/// Serves FR-VLT-12, US-43, NFR-PRF-02. An explicit download of one file (ADR-0018 item 5):
/// Serat reads it, and the operating system's sync client fetches the bytes. Serat
/// opens no connection of its own (ADR-0017). Runs on the blocking pool and reports
/// on [`HYDRATING_EVENT`]. The path is then queued for the watcher's consumer, which
/// indexes it (C6): `index://changed` follows the answer, and may not precede it.
///
/// A file that is already local is not read: the answer is immediate, with no event.
/// That includes every file where the platform gives no signal (Linux, A-09).
///
/// Errors: `PathEscapesVault`; `NotFound` (missing, a directory, or in an ignored
/// folder); `Io` (the download failed, for instance offline); `NotLocal` (still not
/// local after the read, or cancelled).
///
/// `hydrate_cancel` is best effort: every `hydrate` of that path in flight answers
/// `NotLocal` at once and its read stops at the next chunk. A read already blocked in
/// the sync client runs on until that client returns. If the file is local when the
/// read ends, the path is queued for indexing; otherwise the row stays not-local.
/// Nothing in flight is `Ok`. Closing the vault cancels the same way.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HydrateArgs {
    /// Vault-relative path.
    pub path: String,
}

/// `hydrate`'s answer. A file still online only is `IpcError::NotLocal` instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Hydrated {
    /// The file's size.
    #[ts(type = "number")]
    pub size: u64,
}

/// Event [`HYDRATING_EVENT`]: a download `hydrate` is running. One at the start, then
/// at most one every 100 ms, then one with `done`, which is not held back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HydrationProgress {
    /// Session scope.
    pub vault_id: String,
    /// Vault-relative path.
    pub path: String,
    /// Bytes Serat has read. It can stay at zero while the sync client fetches the
    /// whole file before the first read returns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub bytes_so_far: Option<u64>,
    /// The file's size, the same on every event of one download, from the metadata
    /// `hydrate` took before reading. Windows placeholders and macOS dataless files
    /// report the whole file's size with no bytes on disk (ADR-0018, Context). Absent
    /// when the metadata says 0: an empty file, or a client that reports no size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub total_bytes: Option<u64>,
    /// This download is over, however it ended; `hydrate`'s answer says how.
    pub done: bool,
}

/// The download progress event name.
pub const HYDRATING_EVENT: &str = "vault://hydrating";

/// Event `index://changed`: something in the index changed. Throttled to ten
/// per second and coalesced. **Invalidation only**: open views, link caches and
/// backlinks re-query; nothing may treat it as proof that a particular write
/// was indexed (§3.4).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct IndexChanged {
    /// Session scope.
    pub vault_id: String,
    /// Monotonic per session; results from an older generation are stale.
    #[ts(type = "number")]
    pub generation: u64,
}

/// The invalidation event name.
pub const INDEX_CHANGED_EVENT: &str = "index://changed";

// ---------------------------------------------------------------------------
// Bounded flush before close (NFR-REL-01, ADR-0016 §2)
// ---------------------------------------------------------------------------

/// Event `app://closing`: the open vault is about to be closed (the window was asked
/// to close, or another vault is being opened). The editor flushes its pending patch
/// set with `save_patch` and then calls `flush_ack`, once per `attempt`. `save_patch`
/// and `write_file` are accepted while the vault is open.
///
/// A vault switch and a window close emit it whenever a vault is open, and the editor
/// answers also when it holds no note (tasks #390, #391).
///
/// What the ack decides depends on why the vault is closing (architecture §3.1.1 item
/// 6, task #390):
///
/// * **Closing the window** ignores `saved` and closes at the ack or at `deadline_ms`,
///   whichever is first.
/// * **A vault switch** closes the old vault only on an ack for this `attempt` with
///   `saved: true`. Anything else, and no ack by `deadline_ms`, keeps the old vault
///   open and untouched: `app://closing-cancelled` is emitted and `choose_vault`
///   answers `VaultNotClosed`.
///
/// After a close, `save_patch` and `write_file` answer `VaultNotFound`.
///
/// Serves NFR-REL-01, FR-EDT-01, US-35.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppClosing {
    /// The vault being closed; echo it in `flush_ack`.
    pub vault_id: String,
    /// How long `serat-app` waits for the ack.
    #[ts(type = "number")]
    pub deadline_ms: u64,
    /// Which request this is: 1 for the first `app://closing` of the process, and higher
    /// for each one after it. A refused switch can be tried again on the same vault, so
    /// `vault_id` alone does not identify one. Echo it in `flush_ack`.
    pub attempt: u32,
}

/// Arguments to `flush_ack`.
///
/// `flush_ack(args: FlushAckArgs) -> ()`
///
/// The answer to one `app://closing`: the flush is over, and `saved` says how it went.
/// It ends the wait. An ack for a vault that is not closing, or for another attempt, is
/// ignored, and so is a second one for the same attempt: the first answer stands. Never
/// fails. Serves NFR-REL-01, NFR-SEC-06.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FlushAckArgs {
    /// The `vault_id` from `app://closing`.
    pub vault_id: String,
    /// The `attempt` from `app://closing`. An ack without it is for no attempt.
    #[serde(default)]
    pub attempt: u32,
    /// `true` only if no buffer is dirty, in conflict or deleted on disk, and no save is
    /// running. A note deleted on disk answers `false` also with nothing typed, because
    /// the buffer may be the only copy. An ack without it means "not saved".
    #[serde(default)]
    pub saved: bool,
}

/// The closing event name.
pub const APP_CLOSING_EVENT: &str = "app://closing";

/// Event `app://closing-cancelled`: a vault switch was refused and the vault named here
/// stays open (task #390). The editor becomes writable again. Emitted only if this
/// attempt's `app://closing` was, after it, and before `choose_vault` answers
/// `Err(VaultNotClosed)`. The `Err` alone is not enough, because answers and events are
/// not ordered against each other.
///
/// Serves NFR-REL-01, FR-EDT-01, FR-VLT-01.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ClosingCancelled {
    /// The vault that stays open.
    pub vault_id: String,
    /// The `attempt` of the `app://closing` being withdrawn.
    pub attempt: u32,
}

/// The cancelled-closing event name.
pub const APP_CLOSING_CANCELLED_EVENT: &str = "app://closing-cancelled";

/// The bound on the wait for `flush_ack`, in milliseconds.
pub const CLOSING_FLUSH_DEADLINE_MS: u64 = 2000;

// ---------------------------------------------------------------------------
// Quick switcher and link completion (§9.2, §9.3)
// ---------------------------------------------------------------------------

/// Arguments to `switcher_query`.
///
/// `switcher_query(args: SwitcherQueryArgs) -> SwitcherResults`
///
/// Serves FR-NAV-01, NFR-PRF-06, FR-EDT-03. Never fails and never waits:
/// before the index is `Ready` it answers from the tree's paths
/// (`corpus: Tree`). The newest `seq` wins; `serat-app` discards an older query
/// still waiting, and the front end drops any response whose `seq` is not its
/// latest. **An empty answer is never authoritative for a superseded `seq`:** a query
/// discarded while it waited is answered with `discarded: true`, and the front end
/// ignores such a response rather than painting it as "no matches".
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SwitcherQueryArgs {
    /// Increases with every keystroke.
    pub seq: u32,
    /// As typed. A `#` switches to heading mode (§9.2); empty returns the most
    /// frecent notes.
    pub query: String,
    /// At most 50.
    pub limit: u16,
}

/// Results of one switcher query.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SwitcherResults {
    /// Echo of the query's `seq`.
    pub seq: u32,
    /// What the answer was computed from.
    pub corpus: SwitcherCorpus,
    /// Ranked, best first, one per note.
    pub items: Vec<SwitcherItem>,
    /// The query was superseded by a newer one while it waited, and was not computed:
    /// `items` is empty because nothing was asked, not because nothing matched. Ignore
    /// the response.
    pub discarded: bool,
}

/// The corpus an answer came from (goal 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SwitcherCorpus {
    /// Titles, paths, aliases and headings from the `Ready` index.
    Index,
    /// Paths and file names only, from the tree, before the index is `Ready`.
    Tree,
}

/// One switcher result.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SwitcherItem {
    /// Vault-relative path of the note.
    pub path: String,
    /// `notes.title`, when known.
    pub title: Option<String>,
    /// Which candidate matched.
    pub matched: SwitcherMatch,
    /// The matched candidate's text (a title, an alias, a path or a heading).
    pub candidate: String,
    /// Matched ranges in `candidate`, for highlighting.
    pub highlight: Vec<Span>,
    /// The heading, when `matched` is `Heading`.
    pub heading: Option<HeadingRef>,
    /// The shortest link text that resolves back to this note (§9.3), without
    /// brackets — what link completion inserts.
    pub link_text: String,
    /// `false`: the note is stored online only (from the index; ADR-0018 C7). `true`
    /// otherwise, and for a tree-corpus answer, which cannot know: only `false` is shown.
    pub local: bool,
}

/// Which candidate of a note matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SwitcherMatch {
    /// Frontmatter title, H1 or file name.
    Title,
    /// A frontmatter alias.
    Alias,
    /// The vault-relative path.
    Path,
    /// A heading (heading mode).
    Heading,
}

/// A heading inside a note.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HeadingRef {
    /// Heading text.
    pub text: String,
    /// Byte offset of the heading block as indexed; map with ADR-0016's
    /// function when opening (the note may have changed since).
    #[ts(type = "number")]
    pub byte_start: u64,
}

// ---------------------------------------------------------------------------
// Search and property lookup (§4.5 R1, R3)
// ---------------------------------------------------------------------------

/// Arguments to `search`.
///
/// `search(args: SearchArgs) -> Result<IndexRead<SearchOutcome>, IpcError>`
///
/// Serves FR-NAV-02 (note bodies), FR-NAV-08 (text extracted from binaries, in the
/// same ranked list; architecture §4.5, task #363), FR-STR-03, FR-BIN-02. The
/// query is free text, `"phrases"` and at most one `[key:value]` (§4.5); it is
/// parsed in Rust into one of three fixed statements and never reaches FTS5 as
/// syntax.
///
/// **At most one full-text search is in flight per open vault** (§4.5, #15
/// ruling). A query with free text (R1, or R1 + R3) runs on serat-index's one
/// dedicated search connection, which is not part of the read pool. Each
/// full-text search does four things in order:
/// 1. it increments the vault's search generation (an `AtomicU64`) and keeps
///    the new value;
/// 2. it calls `interrupt()` through rusqlite's `get_interrupt_handle()`;
/// 3. it takes the connection's lock, and returns `SearchOutcome::Superseded`
///    without running a statement if the generation has moved on, so a queued
///    stale search never runs;
/// 4. it runs, while a `progress_handler` on that connection interrupts the
///    statement as soon as the generation is no longer its own, so an interrupt
///    that arrived before the statement started is not lost.
///
/// The handler is a callback, not an SQL function, so C-03 holds. Every older
/// call returns `SearchOutcome::Superseded` rather than an error. serat-app
/// waits for the lock inside `spawn_blocking`, off the async executor. So a
/// superseded 230-560 ms search never holds a pooled connection that backlinks or a property lookup
/// is waiting for. A property-only query (R3) runs on the pool and is never
/// interrupted, and neither are `backlinks` or any other read. The front end
/// also drops any response that is not for its latest request.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchArgs {
    /// As typed.
    pub query: String,
    /// Hits to skip.
    pub offset: u32,
    /// At most 50 when the query has free text (R1, R1 + R3), and at most 500
    /// for a property-only `[key:value]` query (R3), which returns all 500 in
    /// one statement rather than ten pages (architecture.md §4.5, ruled on task
    /// #15's measurement). serat-index clamps to the ceiling for the statement
    /// the query selects. It is not an error to exceed it.
    pub limit: u16,
}

/// What a search produced. Degenerate input is an outcome, never an error.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SearchOutcome {
    /// Hits, best first. Empty is a valid answer.
    Hits {
        /// The hits.
        items: Vec<SearchHit>,
    },
    /// The query tokenised to nothing.
    NothingToSearch,
    /// More than one `[key:value]` term.
    TooManyPropertyTerms,
    /// An unbalanced `"`. The search panel does not submit one; this answers
    /// one that arrives anyway, without running a statement (§4.5).
    UnbalancedQuote,
    /// A newer full-text search interrupted this one (`SQLITE_INTERRUPT` on the
    /// search connection). It is not an error, it is never shown to the user, and
    /// the front end discards it, because it has already sent the newer request.
    Superseded,
}

/// One search or property-lookup hit.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchHit {
    /// Vault-relative path of the note or asset the row names. For a sidecar hit,
    /// the **asset's** path (FR-BIN-02). It is not always the file to open: see
    /// [`HitLocation::Note`].
    pub path: String,
    /// Title, when known. For an asset, its sidecar's title first.
    pub title: Option<String>,
    /// `note` or `asset`.
    pub kind: TreeEntryKind,
    /// For an asset hit, its MIME type.
    pub mime: Option<String>,
    /// For an asset hit, the sidecar note that matched. `None` when the match is in
    /// the asset's own extracted text.
    pub sidecar_path: Option<String>,
    /// Where the matching block is, for a full-text hit; `None` for a property-only
    /// hit. One hit is one block, so a sidecar and its asset's text are two hits.
    pub location: Option<HitLocation>,
    /// Snippet with matches delimited by U+0002 … U+0003. Build text nodes only
    /// (T-09); the delimiters can also occur in note text, harmlessly. At most 1 KiB:
    /// serat-app cuts a longer one around its first match.
    pub snippet: Option<String>,
    /// Whether the file on disk has visibly changed since this hit's block was
    /// indexed, so the result row can say "approximate" **before** the click
    /// (search-panel.md; architecture §4.5 "Location", task #79's ruling).
    /// Serves FR-NAV-02, US-05.
    ///
    /// Computed by serat-app after the statement returns, for hits with a
    /// `location` only (at most 50 per page, R1's ceiling), as one `stat` per hit
    /// of the file the block is in (the sidecar for a sidecar hit, otherwise
    /// `path`), compared with the `notes.mtime` and `notes.size` the row was
    /// indexed with. `Some(true)` when either differs or the stat fails; `Some(false)`
    /// when both match. It never reads or hashes the file.
    ///
    /// **A hint, not the authority.** The authority stays the hash compare at
    /// open (`BlockLocation::note_hash` against the bytes just read). A
    /// `Some(false)` hit whose hash nevertheless differs (an edit inside the
    /// mtime granularity that kept the size) is still located by `ord` and
    /// marked approximate after the click, as today. A `Some(true)` hit whose
    /// hash matches (a `touch`, a checkout of identical bytes) jumps exactly,
    /// and the row's marker was merely cautious. Neither case presents a wrong
    /// line as exact.
    ///
    /// **For a [`HitLocation::Asset`] it is the only check.** Opening a binary does
    /// not hash it, so on `Some(true)` the location is approximate and the front
    /// end says so on the row and after opening.
    ///
    /// `None` (absent on the wire) for a property-only hit (it has no block to
    /// be approximate about) and whenever it was not computed. **`None` on a hit
    /// with a location means not checked, never unchanged.** For a note the front
    /// end shows no marker and relies on the click-time check. A binary has no
    /// such check, so for an asset location the front end does not present the
    /// location as known to be current.
    ///
    /// Filled by serat-app (task #88): `None` = property-only hit, or beyond
    /// `STAT_HITS_PER_PAGE` (50), or the stat phase ran out of time or was
    /// superseded. A stat that fails (the file is gone) is `Some(true)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub changed_since_indexed: Option<bool>,
}

/// Where a full-text hit is: by bytes in a Markdown file, or by locator in a binary.
/// Never both, as `blocks` itself has it (FR-NAV-02, FR-NAV-08; task #363).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum HitLocation {
    /// A block of a Markdown file. **The file is `SearchHit::sidecar_path` when that
    /// is set, and `SearchHit::path` otherwise**; it opens in the editor.
    Note(BlockLocation),
    /// A block of text extracted from the binary at `SearchHit::path`. It never opens
    /// in the editor, whatever the format (FR-BIN-19).
    Asset(ExtractedLocation),
}

/// Where a block of extracted text is in its binary (FR-BIN-06).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExtractedLocation {
    /// `blocks.id`, stable until the file is extracted again. A row key, not a handle.
    #[ts(type = "number")]
    pub block_id: i64,
    /// Enclosing headings, when the format has them. Untrusted text (T-09), cut to
    /// 512 bytes at a character boundary.
    pub heading_path: Option<String>,
    /// The locator. `None` if the stored text could not be read as one, which is a
    /// defect that serat-app logs: the hit is still shown and opens at the start.
    pub locator: Option<Locator>,
}

/// A position in a binary, as the front end needs it. serat-app makes it from
/// `blocks.locator` with the one parser of that grammar, `contracts/extractor.rs`'s
/// `Locator`; the front end never parses a locator string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Locator {
    /// PDF: the physical page from 1, which the viewer opens at.
    Page {
        /// Page number.
        page: u32,
    },
    /// PPTX: the slide from 1, hidden ones counted.
    Slide {
        /// Slide number.
        slide: u32,
    },
    /// CSV and XLSX: the rows that hold the match, not the matching cell.
    Cells {
        /// Sheet name, or `None` for CSV. Untrusted text (T-09), cut to 512 bytes at a
        /// character boundary.
        sheet: Option<String>,
        /// The rectangle in A1 notation, `A1:D50`.
        range: String,
    },
    /// DOCX: the nth heading, 0 before the first. EPUB: the item's place in the
    /// spine. EML: the MIME part, the message being 1; an attachment's name is found
    /// at its own part. `SearchHit::mime` tells them apart, and "section" is the
    /// wrong word for the last two (ADR-0024 Amendment 8, ruling 1).
    Section {
        /// Section number.
        section: u32,
    },
}

/// Where a block of a Markdown file is, as indexed.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BlockLocation {
    /// `blocks.id`, stable until the note is re-indexed.
    #[ts(type = "number")]
    pub block_id: i64,
    /// Position of the block in the note.
    pub ord: u32,
    /// Heading breadcrumb, when inside a section.
    pub heading_path: Option<String>,
    /// `true` when the block is the note's property values and not its body
    /// (task #380; FR-STR-01, US-09). The row says "Properties" where a heading path
    /// would stand, and opening it goes to the first line of the properties, not to
    /// `ord`. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub in_properties: Option<bool>,
    /// Byte range of the block as indexed.
    #[ts(type = "number")]
    pub byte_start: u64,
    /// End of that range.
    #[ts(type = "number")]
    pub byte_end: u64,
    /// `notes.hash` the range was indexed from. If the file's hash differs when
    /// it is opened, locate by `ord` and mark the location approximate (§4.5).
    pub note_hash: String,
}

// ---------------------------------------------------------------------------
// Backlinks and anchors (§4.5 R2, §9.3)
// ---------------------------------------------------------------------------

/// Arguments to `backlinks`, `note_anchors` and `note_warnings`.
///
/// `backlinks(args: NotePathArgs) -> Result<IndexRead<Vec<Backlink>>, IpcError>`
/// `note_anchors(args: NotePathArgs) -> Result<IndexRead<NoteAnchors>, IpcError>`
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotePathArgs {
    /// Vault-relative path of the target note, or of the note asked about.
    pub path: String,
}

/// One backlink entry: one per distinct (source note, source block), FR-NAV-04.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Backlink {
    /// Vault-relative path of the linking note.
    pub source_path: String,
    /// Its title, when known.
    pub source_title: Option<String>,
    /// The linking block; `None` when the link is in frontmatter.
    pub block: Option<BlockLocation>,
    /// Block text, cut to 300 characters in Rust; empty for frontmatter.
    pub excerpt: String,
    /// For a frontmatter-origin entry (`block: None`), the frontmatter keys the
    /// links to this note were written under (`owner: "[[Person]]"` gives
    /// `["owner"]`), distinct, in byte order. The pane renders them in place of
    /// the excerpt as `frontmatter: owner` (backlinks-pane.md). Serves FR-NAV-04,
    /// US-03; architecture §4.5 R2 (task #79's ruling).
    ///
    /// **The entry shape does not change:** frontmatter is still one entry per
    /// source note, because R2 groups by (source note, source block) and every
    /// frontmatter link has the same NULL block. Two keys naming this note give
    /// one entry with two keys, not two entries.
    ///
    /// `None` (absent on the wire) for a body link, and also whenever the key is
    /// not known: a link the index could not attribute to a key, or an index
    /// written before the column existed. The front end then renders the bare
    /// word `frontmatter`, which is the degraded state, never an error (design
    /// goal 5). Never `Some` of an empty list.
    ///
    /// Filled since #86 (INDEX_VERSION 12): serat-index records `links.field_key`
    /// and R2 aggregates it; serat-app maps it through unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub frontmatter_keys: Option<Vec<String>>,
}

/// What `[[note#` and `[[note^` complete against (§9.3).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NoteAnchors {
    /// Heading texts, in document order.
    pub headings: Vec<String>,
    /// Block ids (`^id`), in document order.
    pub block_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// Link resolution in the editor (§9.3)
// ---------------------------------------------------------------------------

/// Arguments to `resolve_links`.
///
/// `resolve_links(args: ResolveLinksArgs) -> Result<Vec<LinkResolution>, IpcError>`
///
/// Serves FR-EDT-03, NFR-CMP-01. One call per viewport change, all targets at
/// once. Never waits and never fails for the index; the only error is
/// `IpcError::VaultNotFound` with no vault open (task #181). Before `Ready` it resolves file names
/// against the tree's note paths (`via: Tree`, `subpath_found: None`). Same rule as the index's resolver:
/// case-insensitive, exact path first, then file name with shortest path.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResolveLinksArgs {
    /// The note the links are written in (for `[[#Heading]]`).
    pub source_path: String,
    /// Link targets as written, without brackets or `|display` text. At most 1,000 are
    /// answered (`MAX_LINK_TARGETS`): a longer list is truncated to its first 1,000, and
    /// the answer has that many entries. A viewport batch is tens; the editor never
    /// sends more.
    pub targets: Vec<String>,
}

/// How one link target resolved.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkResolution {
    /// The target as sent.
    pub target: String,
    /// The note or asset it names; `None` = unresolved.
    pub path: Option<String>,
    /// For a `#heading` or `^block` subpath: whether it exists in the target;
    /// `None` when there is no subpath or it cannot be checked yet.
    pub subpath_found: Option<bool>,
    /// What answered.
    pub via: SwitcherCorpus,
}

// ---------------------------------------------------------------------------
// Assets (§7.4, ADR-0017)
// ---------------------------------------------------------------------------

/// The custom scheme viewer bytes come through (ADR-0017). Not a command and
/// not in the command ACL: `serat-asset://localhost/<percent-encoded path>`,
/// or `http://serat-asset.localhost/<path>` on Windows (`useHttpsScheme:
/// false`). GET/HEAD only, PDF and images only, spans capped at 1,000 KiB.
pub const ASSET_SCHEME: &str = "serat-asset";

/// Arguments to `asset_info`.
///
/// `asset_info(args: AssetArgs) -> Result<AssetInfo, IpcError>`
///
/// Serves FR-BIN-01, FR-BIN-11, FR-BIN-12. A vault operation, not an index
/// read: MIME from the extension table, size from a stat, so pdf.js gets its
/// `length` before the index is `Ready`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetArgs {
    /// Vault-relative path. An online-only asset is not opened and `AssetInfo::local`
    /// says so; `hydrate` downloads it first (ADR-0018 item 10).
    pub path: String,
}

/// An asset's metadata.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetInfo {
    /// Vault-relative path.
    pub path: String,
    /// From `serat-core`'s one extension table.
    pub mime: String,
    /// Size on disk.
    #[ts(type = "number")]
    pub bytes: u64,
    /// Whether the scheme will serve it (PDF or image).
    pub viewable: bool,
    /// Its sidecar note, if one exists (ADR-0005, byte-exact name).
    pub sidecar_path: Option<String>,
    /// The asset's validator: the same value as the scheme's `ETag` (size and
    /// mtime of the opened handle, ADR-0017 step 10). Opaque, compared for
    /// equality only. The PDF transport passes it back as
    /// `ReadAssetRangeArgs::if_match` on every span (ADR-0017 Amendment 1).
    /// `None` (absent) for an asset the scheme will not serve (`viewable` is false).
    ///
    /// Implemented by task #98, reusing `asset.rs`'s `etag`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub etag: Option<String>,
    /// `Some(false)`: the file is stored online only and was not opened, so there is
    /// no `etag` and the scheme answers 404. Absent where the platform gives no
    /// signal; never claim "stored locally" from that (ADR-0018 C7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub local: Option<bool>,
}

/// Arguments to `read_asset_range`: the PDF transport on every platform
/// (ADR-0017 Amendment 1, task #94), and the image fallback where a webview
/// will not deliver a custom-scheme 206 (ADR-0017 §Fallback).
///
/// `read_asset_range(args: ReadAssetRangeArgs) -> Result<ArrayBuffer, IpcError>`
///
/// Returns **raw bytes** (`tauri::ipc::Response`), which arrive in JavaScript
/// as an `ArrayBuffer`, not JSON. Granted to `main` on every platform
/// (ADR-0012). It applies the scheme's steps 2–7 and its span cap.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ReadAssetRangeArgs {
    /// Vault-relative path.
    pub path: String,
    /// First byte.
    #[ts(type = "number")]
    pub start: u64,
    /// Bytes wanted; served up to 1,000 KiB.
    pub len: u32,
    /// The `AssetInfo::etag` the load started with. When it is present and the
    /// opened handle's current validator differs, no bytes are served and the
    /// answer is `IpcError::AssetChanged`, carrying the new validator. The transport then
    /// reloads from `asset_info` and shows the 4 s "changed on disk" notice
    /// (ADR-0017 Amendment 1, the scheme's `If-Range` moved into the transport).
    ///
    /// Implemented by task #98. Absent keeps the old behaviour: the check is
    /// skipped and a file changed mid-load is not detected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub if_match: Option<String>,
}

// ---------------------------------------------------------------------------
// Settings and the command registry (§9.3, FR-PLT-05, FR-NAV-06, NFR-USE-01)
// ---------------------------------------------------------------------------

/// `get_ui_settings() -> UiSettings`
///
/// The front end's slice of the settings TOML (FR-PLT-05). The command registry
/// itself lives in the front end; Rust stores only the user's overrides, keyed
/// by command id.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UiSettings {
    /// `editor.live_preview`; `false` selects split preview (FR-EDT-10).
    pub live_preview: bool,
    /// User rebindings, `[keybindings]` in the TOML.
    pub keybindings: Vec<KeybindingOverride>,
    /// `ui.theme` (NFR-USE-03, US-38).
    pub theme: ThemeSetting,
}

/// The colour theme the user chose, `[ui] theme` in the settings TOML.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ThemeSetting {
    /// Follow the operating system.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

/// Arguments to `set_ui_theme`.
///
/// `set_ui_theme(args: SetUiThemeArgs) -> Result<(), IpcError>`
///
/// Writes the settings file and sets the native window theme (every call).
/// No event is emitted: the caller is the only window and already has the value.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetUiThemeArgs {
    /// The new value.
    pub theme: ThemeSetting,
}

/// One user rebinding.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct KeybindingOverride {
    /// Registry id, e.g. `editor.toggle-bold`.
    pub command_id: String,
    /// CodeMirror key notation (`Mod-b`); `None` = deliberately unbound.
    pub key: Option<String>,
}

/// Arguments to `set_live_preview`.
///
/// `set_live_preview(args: SetLivePreviewArgs) -> Result<(), IpcError>`
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetLivePreviewArgs {
    /// The new value.
    pub enabled: bool,
}

/// Arguments to `set_keybinding`.
///
/// `set_keybinding(args: SetKeybindingArgs) -> Result<(), IpcError>`
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetKeybindingArgs {
    /// Registry id.
    pub command_id: String,
    /// What to do with it.
    pub change: KeybindingChange,
}

/// A rebinding.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum KeybindingChange {
    /// Bind to this key (CodeMirror notation).
    Set {
        /// The key.
        key: String,
    },
    /// Leave the command with no binding.
    Unbind,
    /// Remove the override; the registry default applies again.
    Reset,
}

// ---------------------------------------------------------------------------
// The `.serat/` ignore offer (NFR-CMP-04, T-06)
// ---------------------------------------------------------------------------

/// `gitignore_offer_status() -> GitignoreOffer`
///
/// Serves NFR-CMP-04. Whether to show the offer to add `/.serat/` to the
/// vault's ignore file. "Don't ask again" persists in `.serat/prefs.json`,
/// which is safe under C-02: losing the file only shows the offer again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GitignoreOffer {
    /// There is no repository directory at the vault root; nothing to offer.
    NotAGitRepo,
    /// The root ignore file already has a line ignoring `.serat` (`.serat`,
    /// `.serat/`, `/.serat` or `/.serat/`).
    AlreadyIgnored,
    /// The user chose "Don't ask again".
    Declined,
    /// Show the offer.
    Offer,
    /// The ignore file cannot be read without downloading it, or at all, so no offer is
    /// made this time (ADR-0018 C1).
    Unavailable,
}

/// `append_gitignore_entry() -> Result<GitignoreAppended, IpcError>`
///
/// The one write in P1 that is not a Markdown note: **the single named
/// exception to T-06**. Takes **no path**. It appends exactly the line
/// `/.serat/` to the ignore file at the vault root, creating it if absent and
/// adding a newline first if the file does not end in one. Idempotent (a second
/// call finds the line and writes nothing). Atomic (temp-and-rename, the file's
/// existing bytes and line endings preserved). Called only from the offer's
/// explicit confirmation; granted to `main` in the ACL (ADR-0012).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GitignoreAppended {
    /// The ignore file did not exist and was created.
    pub created: bool,
    /// The entry was already there; nothing was written.
    pub already_present: bool,
}

/// `decline_gitignore_offer() -> Result<(), IpcError>`
///
/// Records "Don't ask again" in `.serat/prefs.json`. Writes nothing in the
/// vault outside `.serat/`.
pub const DECLINE_GITIGNORE_OFFER_COMMAND: &str = "decline_gitignore_offer";
