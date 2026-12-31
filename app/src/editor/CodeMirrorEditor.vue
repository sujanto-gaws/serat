<!--
  Task #21 (FR-EDT-01/02/03/10, NFR-PRF-02, NFR-PRF-01; ADR-0006, ADR-0016):
  the hybrid live-preview editor. Builds on task #98's P0 shell (see the
  history in this file's earlier revisions for the shadow-root/CSP
  reasoning, which is unchanged and restated briefly below) by adding:

    - GFM + custom inline Markdown (`markdownLanguage.ts`, `mdExtensions.ts`);
    - the reveal rule (`reveal.ts`, FR-EDT-02) — hides syntax markers except
      on lines the selection intersects, recomputed synchronously on every
      doc/selection/viewport change so it lands within one frame;
    - the single command registry and its one `keymap.of` call
      (`codemirrorSetup.ts`);
    - a per-note `EditorBuffer` (ADR-0016 §2) that turns local edits into
      patch-set saves through a mockable `EditorIpcAdapter`, debounced 1s
      idle, at most 1.8 s after the oldest unsent change (#374) / on blur / on unmount, with at most one
      save in flight;
    - split-preview mode (FR-EDT-10): `livePreview: false` turns off the
      reveal rule (source stays fully raw, `mono-source` throughout — no
      hide/reveal in this mode, which is the point of the fallback) and
      mounts a read-only `Preview.vue` beside the source.

  Still mounted synchronously in `onMounted`, with no `await` before the
  `EditorView` is constructed, and still into a shadow root — CodeMirror's
  runtime CSS (`style-mod`) needs `adoptedStyleSheets`, which only a shadow
  root gets, to satisfy `tauri.conf.json`'s CSP with no `'unsafe-inline'`.
  See `src/startup.ts` and `app/README.md` for why synchronous-mount is
  load-bearing, and task #98/#102's history for the CSP finding.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onErrorCaptured, onMounted, ref, shallowRef, watch } from "vue";

import { isolateHistory, redo, undo } from "@codemirror/commands";
import { ChangeSet, Compartment, EditorState, type Extension, Prec, type Text, Transaction } from "@codemirror/state";
import { EditorView, placeholder } from "@codemirror/view";

import type { CommandRegistry } from "@/editor/commands";
import { buildEditorExtensions, createEditorCommandRegistry, editorScrollExtensions } from "@/editor/codemirrorSetup";
import { EditorBuffer, type SaveOutcome } from "@/editor/buffer";
import { seratMarkdown } from "@/editor/markdownLanguage";
import Preview from "@/editor/Preview.vue";
import ExternalCompare from "@/editor/ExternalCompare.vue";
import { getActivePinia } from "pinia";
import { blockWidgetsExtension, embedHost, onlineEmbedAtCaret, refreshEmbeds } from "@/editor/blockWidgets";
import type { EmbedHost } from "@/hydrate/onlineEmbed";
import type { PreviewEmbeds } from "@/editor/Preview.vue";
import { useHydrationStore } from "@/stores/hydration";
import { minimalReplacement, patchesToChangeSet, planExternal, externalChangeSet } from "@/editor/reconcile";
import { textFromString } from "@/editor/patches";
import { byteOrderMark, fromDisk, newMarkFirst, startOfText } from "@/editor/byteOrderMark";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import { LinkResolver } from "@/editor/linkResolver";
import { watchChoice } from "@/editor/linkChoice";
import { reachOf } from "@/editor/linkReach";
import { changedLine, refusalLine } from "@/editor/linkRefusal";
import { linkExtensions, linkNodeAt } from "@/editor/links";
import { FILE_DRAG, linkMarkup, linkName, writeLink, type LinkFile } from "@/editor/linkText";
import { parseLinkInner, refreshLinks } from "@/editor/linkState";
import { focusQueryResult, queryHost, type QueryHost } from "@/editor/queryBlock";
import { chordMatches } from "@/editor/commands";
import { QueryRunner } from "@/editor/queryRunner";
import { defaultQueryIpc, type QueryIpcAdapter } from "@/ipc/queryAdapter";
import { revealMarkersPlugin } from "@/editor/reveal";
import { adoptEditorStyles } from "@/editor/editorStyles";
import { modeClass, typographyExtensions } from "@/editor/typography";
import { syntaxTree } from "@codemirror/language";
import { defaultLinkIpc, type LinkIpcAdapter } from "@/ipc/linkAdapter";
import { defaultEditorIpc, type EditorIpcAdapter } from "@/ipc/editorAdapter";

/** How long after the last keystroke an idle auto-save fires — ADR-0016 §2:
 * "Saves are triggered by 1 s of idle, by blur, by closing the note and by
 * the save command." */
const AUTOSAVE_IDLE_MS = 1000;
/** The longest a change waits to be sent (#374, NFR-REL-01). Under the promised 2 s, so that a late timer and
 * the write itself still fit inside it. */
const AUTOSAVE_MAX_AGE_MS = 1800;

/** How long a transient notice (confirmation, "disk matches again") stays up. */
const NOTICE_MS = 3000;

const props = withDefaults(
  defineProps<{
    placeholder?: string;
    /** `editor.live_preview` (`UiSettings`) — `false` selects split preview
     * (FR-EDT-10). Reactive: toggling it at runtime reconfigures the live
     * editor without losing the document, selection or undo history. */
    livePreview?: boolean;
    /** The effective theme is dark: CodeMirror's `darkTheme` facet, which picks its base theme's chrome. */
    dark?: boolean;
    ipc?: EditorIpcAdapter;
    /** `resolve_links` / `note_anchors` / `switcher_query` / `index://changed`. */
    linkIpc?: LinkIpcAdapter;
    /** `query` / `index://status`, for the fenced `sq` blocks. */
    queryIpc?: QueryIpcAdapter;
    /** The open vault's `vault_id` (`BootInfo` / `vault://opened`; opaque, compared for equality only).
     * `null`/absent until known: events are then not filtered, since nothing can be
     * compared. Captured per buffer at `loadNote`, so an `app://closing` for the OLD
     * vault of a switch still reaches the buffer that belongs to it (architecture 3.1.1 item 6.7). */
    vaultId?: string | null;
    /** Whether the host shows something over the note: a link asked for is then not written (#436). */
    covered?: () => boolean;
    /** `false` = no vault open (after a failed open): every event is dropped, whatever its id. */
    vaultOpen?: boolean;
    /** The app-wide command registry (architecture.md §9.3). The editor adds its commands to
     * it for as long as it is mounted, so the palette lists them; a private one when absent. */
    commands?: CommandRegistry;
  }>(),
  { livePreview: true, dark: false, vaultId: null, covered: () => false, vaultOpen: true, ipc: () => defaultEditorIpc, linkIpc: () => defaultLinkIpc, queryIpc: () => defaultQueryIpc },
);

const emit = defineEmits<{
  "save-outcome": [outcome: SaveOutcome];
  /** A note the editor dropped (vault switch) still held unwritten text once its saves ended: it is lost. */
  "save-lost": [path: string];
  "dirty-changed": [dirty: boolean];
  "toggle-live-preview": [];
  /** A line for the status strip. */
  say: [message: string];
  /** A file row of the tree was dropped on the note; the caret is where it was dropped. */
  "drop-file": [file: LinkFile];
  "wikilink-click": [target: string];
  "external-link-click": [url: string];
  /** A link in a query result was activated: the host opens the file, at `subpath` (`Heading`) if set. */
  "open-note": [path: string, subpath: string | null];
  /** Follow-link command (FR-EDT-03): the host navigates. `path` is null when unresolved (offer to create). */
  "follow-link": [target: FollowLinkTarget];
  /** *Compare* on an external-change conflict: the host opens a diff of the two texts. */
  "compare-external": [payload: { path: string; mine: string; disk: string }];
  /** A disjoint external edit was merged into unsaved work: the host may show "Updated externally" for 3 s
   * (external-change-notice.md). A clean-buffer reload is silent by spec and emits nothing. */
  "external-merged": [payload: { path: string }];
  /** True while a save cannot proceed and nothing explains it (request_external_diff failed outright):
   * the host shows the persistent "Not saved - file changed on disk" line with Compare (editor.md). */
  "save-blocked": [blocked: boolean];
}>();

const host = ref<HTMLDivElement | null>(null);
let view: EditorView | null = null;
let buffer: EditorBuffer | null = null;
/** Per buffer, the recreations of its deleted note, writes it does not count as saves: whether any of them
 * wrote it. Kept per buffer, so that one that never ends holds back no other note's report. */
const recreations = new WeakMap<EditorBuffer, Promise<boolean | undefined>>();
let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
/** Runs from the oldest change no save has taken yet; never restarted by a later one. */
let maxAgeTimer: ReturnType<typeof setTimeout> | null = null;

const revealCompartment = new Compartment();
/** Live-preview-only extensions: the inline reveal rule and block widgets. Split
 * mode (FR-EDT-10) drops both together. */
const liveExtensions: Extension[] = [revealMarkersPlugin, blockWidgetsExtension()];
/** `serat-live` or `serat-source` on `.cm-editor`: the switch the design CSS keys on (serif prose and
 * headings vs mono-source throughout). Reconfigured with `revealCompartment`, never rebuilt. */
const modeCompartment = new Compartment();
let unlistenFonts: (() => void) | null = null;
function onFontsLoaded(): void {
  view?.requestMeasure();
}
const dirty = ref(false);
/** The split-preview pane's input. Holds the immutable `Text` snapshot (shallow: never proxied), not a string:
 * stringifying per keystroke cost O(doc) in every mode (#171, NFR-PRF-02). `Preview` stringifies after its debounce. */
const previewSource = shallowRef<string | Text>("");
/** True only while `loadNote`/`setText` replace the whole state — that must
 * not be recorded as a pending edit against the fresh buffer it accompanies,
 * or the note would be "dirty" the instant it opens. */
let suppressChangeTracking = false;

function markDirty(): void {
  const next = buffer?.isDirty ?? false;
  if (next !== dirty.value) {
    dirty.value = next;
    emit("dirty-changed", next);
  }
}

async function performSave(explicit = false): Promise<SaveOutcome | null> {
  if (!buffer) return null;
  if (deleted.value) {
    // The note was deleted on disk (ADR-0016 §4): only the save command
    // recreates it, never an idle or blur trigger.
    if (!explicit) return null;
    const before = recreations.get(buffer);
    const recreated = recreateDeletedNote();
    recreations.set(buffer, Promise.all([before, recreated]).then(([done, now]) => done === true || now?.kind === "saved"));
    return recreated;
  }
  const started = buffer;
  const outcome = await started.save(props.ipc, { explicit });
  reportSave(started, outcome);
  return outcome;
}

/** How a save of `started` ended, the first or a queued one. */
function reportSave(started: EditorBuffer, outcome: SaveOutcome): void {
  markDirty();
  if (started !== buffer) return; // dropped: says nothing about the open note; `reportIfLost` sees to its text
  if (outcome.kind === "saved") blocked.value = false;
  emit("save-outcome", outcome);
  // ADR-0016 §2: a StaleHash always asks for the diff right away; it does not
  // wait for an event that may already have been dropped.
  if (outcome.kind === "stale" && errorKind(outcome.error) === "stale_hash") {
    void requestFreshDiff(started);
  }
}

function errorKind(error: unknown): string | null {
  return typeof error === "object" && error !== null ? ((error as { kind?: string }).kind ?? null) : null;
}

// ---------------------------------------------------------------------------
// External-change reconciliation (ADR-0016 §2-§4, FR-VLT-05, NFR-REL-01, C-04)
// ---------------------------------------------------------------------------

interface ExternalConflict {
  /** The edit script, when one exists (null after a StaleHash with no diff). */
  change: Extract<ExternalChange, { kind: "changed" }> | null;
  /** The disk hash the conflict was found at. */
  newHash: string;
}

const conflict = ref<ExternalConflict | null>(null);
const deleted = ref(false);
/** How many times the note has been reported gone, to know of a report that came during a write. */
let deletions = 0;

/** The note is reported gone from disk. */
function markDeleted(): void {
  // A new deletion: what recreated the note before says nothing about this one.
  if (!deleted.value && buffer) recreations.delete(buffer);
  deleted.value = true;
  deletions += 1;
  held = []; // a change held from before the deletion must not bring the note back
  notice.value = "This note was deleted on disk. Your text is kept; save to recreate it.";
}

/** The file is there again: the buffer is an ordinary one, to be matched with it. */
function liftDeletion(): void {
  if (!deleted.value) return;
  deleted.value = false;
  notice.value = null;
}
const notice = ref<string | null>(null);
/** The conflict notice folded into a brass dot (`Esc` on the focused card); the conflict stays pending. */
const minimised = ref(false);
/** The in-place diff (the "Comparing" state of external-change-notice.md). */
const comparing = ref<{ path: string; mine: string; disk: string; resolvable: boolean } | null>(null);
const compareView = ref<InstanceType<typeof ExternalCompare> | null>(null);
/* What the compare view lies over is `inert` while it does (#422): no key, Tab or paste reaches a note nobody
   sees, nor the notice's buttons under the view. It follows `comparing`, so what closes the view lifts it; a view
   that could not be drawn leaves `comparing` set, and the hook below clears it. */
const underCompare = computed(() => (comparing.value ? true : undefined));
// A view that failed to draw is a comment node in the page: nothing is covering the note, and nothing would take
// Esc. A choice that throws leaves the view drawn, and it stays.
onErrorCaptured(() => {
  void nextTick(() => {
    if (comparing.value && !(compareView.value?.$el instanceof HTMLElement)) comparing.value = null;
  });
});
// The view gone, however it went: keys that were in it go back to the note, caret and selection as they were.
watch(comparing, async (now, was) => {
  if (now || !was) return;
  const at = document.activeElement; // asked before the view is taken out of the page
  if (at && at !== document.body && !(compareView.value?.$el as HTMLElement | undefined)?.contains(at)) return;
  await nextTick(); // the note takes no focus until it is no longer inert
  view?.focus();
});
/** A refused save that nothing explains: `request_external_diff` itself failed. */
const blocked = ref(false);
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

watch(blocked, (v) => emit("save-blocked", v));
watch(conflict, (c, was) => {
  if (c && !was) minimised.value = false; // a fresh conflict shows the full notice
  if (!c) {
    minimised.value = false;
    if (comparing.value?.resolvable) comparing.value = null;
  }
});

/** A short status line that clears itself (confirmations, "disk matches again"). */
function flashNotice(text: string): void {
  if (noticeTimer) clearTimeout(noticeTimer);
  notice.value = text;
  noticeTimer = setTimeout(() => {
    noticeTimer = null;
    if (notice.value === text) notice.value = null;
  }, NOTICE_MS);
}

const DISK_MATCHES = "The file on disk matches your last save again; nothing to compare.";

/** The disk equals the base again: the stale block is lifted, and a dirty buffer must resume saving
 * (otherwise it sits unsaved until the next keystroke). */
function resumeAfterDiskMatches(b: EditorBuffer): void {
  b.clearStale();
  blocked.value = false;
  markDirty();
  if (b.isDirty) scheduleAutosave();
  flashNotice(DISK_MATCHES);
}
/** `ExternalChange`s that arrived while a save was in flight (§2: held, not applied). */
let held: Array<Extract<ExternalChange, { kind: "changed" }>> = [];
let draining = false;

/** Dispatches reconciled changes into the live document: marked
 * `addToHistory(false)` so the cursor and undo history map through them and
 * undo never reverts someone else's edit, and never recorded as a local edit. */
function dispatchExternal(changes: ChangeSet): void {
  if (!view || changes.empty) return;
  suppressChangeTracking = true;
  try {
    for (const step of newMarkFirst(view.state.doc, changes)) {
      view.dispatch({ changes: step, annotations: [Transaction.addToHistory.of(false), fromDisk.of(true)] });
    }
  } finally {
    suppressChangeTracking = false;
  }
}

async function onExternalChange(change: ExternalChange): Promise<void> {
  const b = buffer;
  if (!b || change.path !== b.path) return;
  // "Session scope; discard if it is not the open vault" (contracts/ipc.rs).
  if (!isOurVault(change.vault_id)) return;
  if (change.kind === "deleted") {
    markDeleted();
    return;
  }
  liftDeletion();
  if (b.isSaving) {
    held.push(change);
    if (!draining) void drainHeld(b);
    return;
  }
  await handleChange(b, change);
}

async function drainHeld(b: EditorBuffer): Promise<void> {
  draining = true;
  try {
    await b.settled();
    const queue = held;
    held = [];
    if (b !== buffer) return;
    for (const change of queue) await handleChange(b, change);
  } finally {
    draining = false;
  }
}

async function handleChange(b: EditorBuffer, change: Extract<ExternalChange, { kind: "changed" }>): Promise<void> {
  if (b !== buffer) return;
  // Only a change expressed against the current base is applied; anything else
  // is dropped and a fresh diff is requested (§2).
  if (change.base_hash !== b.baseHash) {
    await requestFreshDiff(b);
    return;
  }
  applyChange(b, change);
}

/** Resolves `true` when the answer shows the file is there, `false` when it is not or nothing was learnt. */
async function requestFreshDiff(b: EditorBuffer): Promise<boolean> {
  let answer: ExternalChange | null;
  try {
    answer = await props.ipc.requestExternalDiff({ path: b.path, base_hash: b.baseHash });
  } catch (error) {
    if (b !== buffer) return false;
    if (errorKind(error) === "stale_hash") {
      // serat-app no longer holds the base bytes: no guess, conflict path (§2).
      liftDeletion();
      conflict.value = { change: null, newHash: (error as { current_hash: string }).current_hash };
      return true;
    } else if (b.isStale) {
      // The request failed outright after a refused save: nothing explains the refusal, so say so
      // (persistently) rather than sit at "Unsaved" with no indication (editor.md, StaleHash).
      blocked.value = true;
    }
    return false;
  }
  if (b !== buffer) return false;
  if (answer?.kind === "deleted") {
    markDeleted();
    return false;
  }
  liftDeletion();
  if (answer === null) {
    resumeAfterDiskMatches(b); // disk equals the base: nothing diverged after all
    return true;
  }
  // Computed against the base we just sent, so it must match; if it somehow
  // does not, do not loop: treat as an unmergeable conflict.
  if (answer.base_hash !== b.baseHash) {
    conflict.value = { change: null, newHash: answer.new_hash };
    return true;
  }
  applyChange(b, answer);
  return true;
}

function applyChange(b: EditorBuffer, change: Extract<ExternalChange, { kind: "changed" }>): void {
  let external;
  try {
    external = externalChangeSet(b.baseText, change.edits);
  } catch {
    conflict.value = { change: null, newHash: change.new_hash }; // unusable positions: no merge on guessed coordinates
    return;
  }
  const local = b.isDirty ? b.composedPending() : null;
  const plan = planExternal(external, local);
  switch (plan.kind) {
    case "hash-only":
      // edits = [] with a new hash (e.g. CRLF<->LF flip): the base Text already
      // equals disk in the line model; only the hash moves, silently.
      b.adoptExternal(external, change.new_hash, local);
      break;
    case "apply-clean":
      dispatchExternal(plan.external);
      b.adoptExternal(plan.external, change.new_hash, null);
      break;
    case "apply-rebased":
      dispatchExternal(plan.externalOnDoc);
      b.adoptExternal(plan.external, change.new_hash, plan.localRebased);
      emit("external-merged", { path: b.path });
      break;
    case "conflict":
      conflict.value = { change, newHash: change.new_hash };
      notice.value = null;
      return;
  }
  conflict.value = null;
  markDirty();
  if (b.isDirty) scheduleAutosave();
}

/** The disk text behind a conflict: derived from the edit script when there is
 * one, else read (and verified) from disk. */
async function diskTextFor(b: EditorBuffer, c: ExternalConflict): Promise<{ text: string; hash: string } | null> {
  if (c.change) {
    try {
      return { text: externalChangeSet(b.baseText, c.change.edits).apply(b.baseText).toString(), hash: c.newHash };
    } catch {
      /* fall through to a read */
    }
  }
  const file = await props.ipc.readFile({ path: b.path });
  if (file.hash !== c.newHash) {
    // The disk moved again while the notice was up: ask for a fresh diff.
    conflict.value = null;
    await requestFreshDiff(b);
    return null;
  }
  return { text: file.text, hash: file.hash };
}

/** *Keep mine* (§4): re-base the buffer onto the disk version. The edit script
 * from disk to the buffer is computed in Rust by `rebase_buffer`; adopting the
 * disk hash over the old-base ChangeSet would corrupt the file. */
async function keepMine(): Promise<void> {
  const b = buffer;
  const c = conflict.value;
  if (!b || !c || !view) return;
  const disk = await diskTextFor(b, c);
  if (!disk || b !== buffer) return;
  let patches;
  try {
    patches = await props.ipc.rebaseBuffer({ path: b.path, disk_hash: disk.hash, buffer: view.state.doc.toString() });
  } catch (error) {
    if (errorKind(error) === "stale_hash") {
      conflict.value = null;
      await requestFreshDiff(b);
    }
    return;
  }
  b.rebaseOnto(disk.text, disk.hash, patchesToChangeSet(textFromString(disk.text), patches));
  conflict.value = null;
  blocked.value = false;
  markDirty();
  if (b.isDirty) scheduleAutosave();
  flashNotice("Keeping your version \u2014 the external change will be replaced when you save.");
}

/** *Take theirs* (§4): replace the buffer in one history-recorded transaction,
 * so undo brings back what was typed. Trimmed to the changed middle so a cursor
 * outside it stays put. */
async function takeTheirs(): Promise<void> {
  const b = buffer;
  const c = conflict.value;
  if (!b || !c || !view) return;
  const disk = await diskTextFor(b, c);
  if (!disk || b !== buffer || !view) return;
  const replacement = minimalReplacement(view.state.doc.toString(), textFromString(disk.text).toString());
  suppressChangeTracking = true;
  try {
    // History-recorded on purpose, and isolated so one undo reverts exactly this step.
    view.dispatch({ changes: replacement, annotations: [isolateHistory.of("full"), fromDisk.of(true)] });
  } finally {
    suppressChangeTracking = false;
  }
  b.rebaseOnto(disk.text, disk.hash, null);
  conflict.value = null;
  blocked.value = false;
  markDirty();
  flashNotice("Took the disk version \u2014 undo brings back what you typed.");
}

/** Asks serat-app for the diff against the current base right now (ADR-0016 section 2, rule 3):
 * the disk may have moved since the notice went up. Returns the conflict to compare against,
 * or null when there is nothing to compare any more (the disk equals the base again, the note
 * was deleted, or the buffer changed). A failed request keeps the conflict we already have. */
async function refreshConflict(b: EditorBuffer, c: ExternalConflict): Promise<ExternalConflict | null> {
  let answer: ExternalChange | null;
  try {
    answer = await props.ipc.requestExternalDiff({ path: b.path, base_hash: b.baseHash });
  } catch (error) {
    if (errorKind(error) === "stale_hash") {
      return { change: null, newHash: (error as { current_hash: string }).current_hash };
    }
    return c;
  }
  if (b !== buffer) return null;
  if (answer === null) {
    conflict.value = null; // disk equals the base: nothing diverged after all
    resumeAfterDiskMatches(b);
    return null;
  }
  if (answer.kind === "deleted") {
    conflict.value = null;
    markDeleted();
    return null;
  }
  if (answer.base_hash !== b.baseHash) return { change: null, newHash: answer.new_hash };
  return { change: answer, newHash: answer.new_hash };
}

/** *Compare*: hands both texts to the host; nothing is changed or discarded. */
async function compareExternal(): Promise<void> {
  const b = buffer;
  const c0 = conflict.value;
  if (!b || !c0 || !view) return;
  const c = await refreshConflict(b, c0);
  if (!c || b !== buffer || !view) return;
  conflict.value = c;
  const disk = await diskTextFor(b, c);
  if (!disk || b !== buffer || !view) return;
  const mine = view.state.doc.toString();
  emit("compare-external", { path: b.path, mine, disk: disk.text });
  comparing.value = { path: b.path, mine, disk: disk.text, resolvable: true };
}

/** *Compare* from the persistent "Not saved - file changed on disk" line: there is no conflict to
 * resolve, only a refused save, so read the disk and show both (inspection only). */
async function compareWithDisk(): Promise<void> {
  const b = buffer;
  if (!b || !view) return;
  try {
    const file = await props.ipc.readFile({ path: b.path });
    if (b !== buffer || !view) return;
    const mine = view.state.doc.toString();
    emit("compare-external", { path: b.path, mine, disk: file.text });
    comparing.value = { path: b.path, mine, disk: file.text, resolvable: false };
  } catch {
    flashNotice("Could not read the file on disk to compare.");
  }
}

async function resolveFromCompare(action: () => Promise<void>): Promise<void> {
  await action();
  comparing.value = null;
}

/** ADR-0016 §4: a note deleted on disk keeps its buffer; the save command then
 * recreates it through `write_file` with `base_hash: null`. */
async function recreateDeletedNote(): Promise<SaveOutcome | null> {
  const b = buffer;
  if (!b || !view) return null;
  const text = view.state.doc.toString();
  const sent = b.pendingCount;
  const base = b.baseHash;
  const reported = deletions;
  try {
    const written = await props.ipc.writeFile({ path: b.path, text, base_hash: null });
    // Unless a difference has moved the base meanwhile, the text sent is the base now.
    if (b.baseHash === base) b.recreated(text, written.hash, sent);
    if (b !== buffer) return { kind: "saved", written }; // dropped meanwhile: the open note is not touched
    // Reported gone again while it was written: stays deleted. If that was late news of the first time,
    // the next save finds the file there and lifts it.
    if (deletions === reported) liftDeletion();
    markDirty();
    if (b.isDirty && !deleted.value) scheduleAutosave(); // typed while it was written
    const outcome: SaveOutcome = { kind: "saved", written };
    emit("save-outcome", outcome);
    return outcome;
  } catch (error) {
    const outcome: SaveOutcome = { kind: "rejected", error };
    // Nothing to say once the note is there again, written by an earlier command or by someone else.
    if (b !== buffer || !deleted.value) return outcome;
    // Refused because the file is back: matched, merged or put to the user, like any other difference.
    if (errorKind(error) === "stale_hash" && (await requestFreshDiff(b))) return outcome;
    if (b === buffer) emit("save-outcome", outcome);
    return outcome;
  }
}

// ---------------------------------------------------------------------------
// Clean close (NFR-REL-01, FR-EDT-01; architecture.md 3.1.1 item 6)
// ---------------------------------------------------------------------------

/** The vault the current buffer was loaded from; `null` when not known then. */
let bufferVaultId: string | null = null;

/** True unless both sides know their vault id and they differ. */
function isOurVault(id: string): boolean {
  if (!props.vaultOpen) return false; // no vault open: nothing is current (task #103)
  const mine = bufferVaultId ?? props.vaultId;
  return mine === null || mine === undefined || mine === id;
}

watch(
  () => props.vaultId,
  (id) => {
    // A buffer opened before the id was known belongs to the vault the store then announces. The
    // store's id is authoritative (BootInfo at launch, `vault://opened` later; the index_status
    // fallback can only fill an empty id at launch and never after an announcement), so this can no
    // longer tag a B buffer with A's id (#91; #80's switch UI builds on it).
    if (id && buffer && bufferVaultId === null) bufferVaultId = id;
    indexWasReady = false;
    forgetResolutions(); // the other vault's answers are not this one's (#436)
  },
);

/** Drops every cached link answer and has the links on screen asked again. */
function forgetResolutions(): void {
  resolver.invalidate();
  view?.dispatch({ effects: refreshLinks.of(null) });
}
let indexWasReady = false;

/** `vault_id`s whose close flush has started: `app://closing` is emitted once per close, but
 * the ack must be sent exactly once whatever the transport does. */
const closingSeen = new Set<string>();

async function onClosing(closing: AppClosing): Promise<void> {
  if (!isOurVault(closing.vault_id)) return; // another vault's close: not ours to ack
  // Never removed: one close, one flush, one ack per vault id, literally (ids are unique per open).
  if (closingSeen.has(closing.vault_id)) return;
  closingSeen.add(closing.vault_id);
  freeze(); // from here to the adoption nothing typed could be saved (#151)

  try {
    cancelSaveTimers();
    const b = buffer;
    if (b && !deleted.value) {
      // Awaits an in-flight save, then issues the coalesced remainder. A StaleHash, a refusal or an
      // error leaves the buffer dirty and untouched (C-04: never re-serialised); we ack anyway,
      // because the conflict path needs a user and the close does not wait for one. That buffer's
      // edits are lost at exit: the same residual as a crash during a conflict (architecture 3.1.1
      // item 6), recorded rather than hidden.
      //
      // No deadline race: we never ack while a save is still in flight. An early ack would end the
      // core's wait and refuse an in-transit save_patch; the core's own 2 s bound is the backstop
      // for a save that hangs, and the late ack after it is ignored.
      await b.flush(props.ipc).catch(() => false);
      markDirty();
    }
    // A note deleted on disk is NOT recreated by a close (only the explicit save command does,
    // ADR-0016 section 4): its unsaved text is lost at exit, the same recorded residual.
  } finally {
    try {
      await props.ipc.flushAck({ vault_id: closing.vault_id });
    } catch {
      /* never fails by contract; if the transport does, the core's bound is the backstop */
    }
  }
}

function scheduleAutosave(): void {
  if (autosaveTimer) clearTimeout(autosaveTimer);
  autosaveTimer = setTimeout(() => {
    void performSave();
  }, AUTOSAVE_IDLE_MS);
  if (maxAgeTimer === null) startMaxAge();
}

function startMaxAge(): void {
  maxAgeTimer = setTimeout(() => {
    maxAgeTimer = null;
    if (maySaveByAge()) void performSave(); // while one is running this queues the next behind it
  }, AUTOSAVE_MAX_AGE_MS);
}

/** After a save that failed with `io`: unsaved text is tried again
 * 1.8 s on, typing or not (ADR-0016 §2), also when the editor was unmounted while the save ran. A closing
 * vault is left alone; a conflict or a deletion stops it when the timer fires. */
function retryUnsaved(): void {
  cancelMaxAge();
  if (!frozen) startMaxAge();
}

/** Text that cannot be saved as things are is not retried on a clock: a refused save (until one goes
 * through or the buffer is reconciled; an `io` failure is not a refusal) and an open conflict keep the behaviour they have with the idle save
 * alone. A deleted note is `performSave`'s own refusal, and a closing vault's editor is read-only. */
function maySaveByAge(): boolean {
  return conflict.value === null && (buffer?.maySaveByAge ?? false);
}

function cancelMaxAge(): void {
  if (maxAgeTimer) clearTimeout(maxAgeTimer);
  maxAgeTimer = null;
}

function cancelSaveTimers(): void {
  if (autosaveTimer) clearTimeout(autosaveTimer);
  autosaveTimer = null;
  cancelMaxAge();
}

const resolver = new LinkResolver(props.linkIpc);
// Online-only embeds (FR-VLT-12): without an app-wide store (a bare mount) embeds draw as before.
const embeds: EmbedHost | null = getActivePinia()
  ? {
      store: useHydrationStore(),
      open: (path) => emit("open-note", path, null),
      resized: () => view?.requestMeasure(),
    }
  : null;
const previewEmbeds: PreviewEmbeds | undefined = embeds
  ? {
      host: embeds,
      resolve: async (target) => {
        const source = buffer?.path;
        const [answer] = source ? await resolver.resolve(source, [target]) : [];
        return answer?.path ?? null;
      },
    }
  : undefined;
// A file learnt to be online only, or one that arrived, changes which widgets stand (never a keystroke).
if (embeds) {
  watch(
    () => Object.keys(embeds.store.embeds).join("\0"),
    () => view?.dispatch({ effects: refreshEmbeds.of(null) }),
  );
}
let unlistenIndexChanged: (() => void) | null = null;
let unlistenIndexStatus: (() => void) | null = null;
const queries = new QueryRunner(props.queryIpc);
const queryBlocks: QueryHost = {
  runner: queries,
  getPath: () => buffer?.path ?? null,
  isFocusChord: (event) => {
    const binding = registry.effectiveBinding("query.focus");
    return binding !== null && chordMatches(binding, event, registry.platform === "mac");
  },
  actions: {
    resolveLinks: (fromPath, targets) => resolver.resolve(fromPath, targets),
    openPath: (path) => emit("open-note", path, null),
    openLink: (target, fromPath) => {
      void (async () => {
        const [answer] = fromPath ? await resolver.resolve(fromPath, [target]) : [];
        const { subpath } = parseLinkInner(target);
        if (answer?.path) emit("open-note", answer.path, subpath);
        else emit("follow-link", { target, subpath, path: null, subpathFound: null, isEmbed: false });
      })();
    },
  },
};
let unlistenExternal: (() => void) | null = null;
let unlistenClosing: (() => void) | null = null;

export interface FollowLinkTarget {
  /** As written, minus brackets and `|display`. */
  target: string;
  /** The `#Heading` / `^id` part, if any. */
  subpath: string | null;
  /** Resolved vault path, or null if unresolved. */
  path: string | null;
  subpathFound: boolean | null;
  isEmbed: boolean;
}

/** Mod-Enter: a wikilink/embed under the cursor is resolved and handed to the
 * host to open; an external URL goes to the system-opener event. Never
 * navigates itself, never edits the document. */
function followLinkUnderCursor(v: EditorView): boolean {
  const pos = v.state.selection.main.head;
  const node = linkNodeAt(v.state, pos);
  if (node) {
    const source = buffer?.path ?? null;
    void (async () => {
      const [answer] = source ? await resolver.resolve(source, [node.link.target]) : [];
      emit("follow-link", {
        target: node.link.target,
        subpath: node.link.subpath,
        path: answer?.path ?? null,
        subpathFound: answer?.subpath_found ?? null,
        isEmbed: node.isEmbed,
      });
    })();
    return true;
  }
  for (let n: ReturnType<ReturnType<typeof syntaxTree>["resolveInner"]> | null = syntaxTree(v.state).resolveInner(pos, -1); n; n = n.parent) {
    if (n.name === "URL") {
      const url = v.state.sliceDoc(n.from, n.to);
      if (/^https?:\/\//i.test(url)) {
        emit("external-link-click", url);
        return true;
      }
    }
  }
  return false;
}

const idsBefore = new Set(props.commands?.list().map((c) => c.id) ?? []);
const registry = createEditorCommandRegistry(
  {
  save: () => {
    void performSave(true); // an explicit command may retry a refused save
    return true;
  },
  toggleLivePreview: () => {
    emit("toggle-live-preview");
    return true;
  },
  followLink: (v) => followLinkUnderCursor(v),
  focusQuery: (v) => focusQueryResult(v),
  },
  undefined,
  props.commands,
);
const ownCommandIds = registry.list().map((c) => c.id).filter((id) => !idsBefore.has(id));
const keymapCompartment = new Compartment();
/** Rebindings arrive after mount (settings are read asynchronously): rebuild the one keymap. */
const unsubscribeRegistry = registry.subscribe(() => {
  try {
    view?.dispatch({ effects: keymapCompartment.reconfigure(buildEditorExtensions(registry)) });
  } catch {
    // An override that collides is refused by the registry; keep the keymap in force.
  }
});

/** True from the close ack of a vault switch until the new vault is adopted (or the switch is known not to
 * have happened): typing then would be lost with the buffer (#151). */
let frozen = false;
const freezeCompartment = new Compartment();
const darkCompartment = new Compartment();
const FROZEN_EXTENSIONS: Extension = Prec.highest([EditorState.readOnly.of(true), EditorView.editable.of(false)]);

/** Read-only until `thaw` or the buffer is closed. */
function freeze(): void {
  frozen = true;
  view?.dispatch({ effects: freezeCompartment.reconfigure(FROZEN_EXTENSIONS) });
}
function thaw(): void {
  frozen = false;
  view?.dispatch({ effects: freezeCompartment.reconfigure([]) });
  // A clock already running keeps its time: restarting it would put the save off.
  if (maxAgeTimer === null) startMaxAge();
}

/** Why a vault switch must not start now, or `null` when nothing would be lost: the close flush cannot
 * save a conflicted, deleted or unsaved buffer, and the switch then discards it (#151). */
async function unsafeToClose(): Promise<string | null> {
  if (!buffer) return null;
  const refusal = (): string | null => {
    if (conflict.value !== null) return "the open note has a conflict with the file on disk";
    if (deleted.value) return "the open note was deleted on disk and has unsaved text";
    if (blocked.value || (buffer?.isDirty ?? false)) return "the open note has changes that could not be saved yet";
    return null;
  };
  if (conflict.value !== null || deleted.value) return refusal();
  if (buffer.isDirty) {
    // A pending autosave is not a reason to refuse: save now, refuse only if that fails.
    cancelSaveTimers();
    await performSave().catch(() => null);
    markDirty();
  }
  return refusal();
}

function buildExtensions(livePreview: boolean): Extension[] {
  return [
    freezeCompartment.of(frozen ? FROZEN_EXTENSIONS : []),
    // Read-only until `loadNote` installs a buffer: text typed in any earlier
    // window would have no base to be a patch against (C-04, NFR-REL-01).
    EditorState.readOnly.of(!buffer),
    EditorView.editable.of(!!buffer),
    byteOrderMark,
    seratMarkdown(),
    queryHost.of(queryBlocks),
    embeds ? embedHost.of(embeds) : [],
    darkCompartment.of(EditorView.darkTheme.of(props.dark)),
    revealCompartment.of(livePreview ? liveExtensions : []),
    modeCompartment.of(modeClass(livePreview ? "live" : "source")),
    ...typographyExtensions(),
    ...linkExtensions({
      ipc: props.linkIpc,
      resolver,
      getSourcePath: () => buffer?.path ?? null,
      say: (m) => emit("say", m),
      covered,
    }),
    fileDrop,
    keymapCompartment.of(buildEditorExtensions(registry)),
    EditorView.lineWrapping,
    ...editorScrollExtensions(), // NFR-PRF-02: CM owns the scroll; see codemirrorSetup.ts
    EditorView.contentAttributes.of({ spellcheck: "false", "aria-label": "editor" }),
    EditorView.domEventHandlers({
      blur: () => {
        void performSave();
        return false;
      },
    }),
    EditorView.updateListener.of((update) => {
      if (update.docChanged) {
        if (!suppressChangeTracking) {
          const composed = update.transactions.map((tr) => tr.changes).reduce((acc, cs) => acc.compose(cs));
          buffer?.recordChange(composed);
          markDirty();
          scheduleAutosave();
        }
        previewSource.value = update.state.doc;
      }
    }),
    ...(props.placeholder ? [placeholder(props.placeholder)] : []),
  ];
}

onMounted(() => {
  if (!host.value) {
    return;
  }
  const shadowRoot = host.value.attachShadow({ mode: "open" });
  adoptEditorStyles(shadowRoot); // the design CSS reaches `.cm-editor` only inside this root
  // CodeMirror measures line heights once; a face that finishes loading afterwards changes them (editor.md, Fonts).
  if (typeof document !== "undefined" && document.fonts?.addEventListener) {
    document.fonts.addEventListener("loadingdone", onFontsLoaded);
    unlistenFonts = () => document.fonts.removeEventListener("loadingdone", onFontsLoaded);
  }
  // `index://changed` is invalidation only (§3.4): drop cached resolutions and
  // ask the links plugin to rescan the viewport.
  props.linkIpc
    .onIndexChanged(() => {
      resolver.invalidate();
      queries.invalidate();
      embeds?.store.asked.clear(); // a file may have been freed or fetched since it was asked about
      view?.dispatch({ effects: refreshLinks.of(null) });
    })
    .then((unlisten) => {
      if (view) unlistenIndexChanged = unlisten;
      else unlisten();
    })
    .catch(() => {
      /* no event channel (tests, early boot): links resolve on the next scan only */
    });
  props.queryIpc
    .onIndexStatus((status) => {
      const ready = status.state.kind === "ready";
      if (ready) queries.indexReady();
      // An open that commits nothing sends no `index://changed`, and the tree's answers would stay (#436).
      if (ready && !indexWasReady) forgetResolutions();
      indexWasReady = ready;
    })
    .then((unlisten) => {
      if (view) unlistenIndexStatus = unlisten;
      else unlisten();
    })
    .catch(() => {
      /* no event channel (tests, early boot): `index://changed` still re-runs */
    });
  props.ipc
    .onExternalChange((change) => void onExternalChange(change))
    .then((unlisten) => {
      if (view) unlistenExternal = unlisten;
      else unlisten();
    })
    .catch(() => {
      /* no event channel (tests, early boot): StaleHash still requests the diff */
    });
  props.ipc
    .onClosing((closing) => void onClosing(closing))
    .then((unlisten) => {
      if (view) unlistenClosing = unlisten;
      else unlisten();
    })
    .catch(() => {
      /* no event channel (tests, early boot) */
    });
  view = new EditorView({
    parent: shadowRoot,
    state: EditorState.create({
      doc: "",
      extensions: buildExtensions(props.livePreview),
    }),
  });
});

onBeforeUnmount(() => {
  unsubscribeRegistry();
  if (props.commands) for (const id of ownCommandIds) registry.unregister(id);
  unlistenIndexChanged?.();
  unlistenIndexChanged = null;
  unlistenIndexStatus?.();
  unlistenIndexStatus = null;
  queries.reset();
  unlistenExternal?.();
  unlistenExternal = null;
  unlistenClosing?.();
  unlistenClosing = null;
  cancelSaveTimers();
  void performSave();
  unlistenFonts?.();
  unlistenFonts = null;
  view?.destroy();
  view = null;
});

watch(
  () => props.livePreview,
  (enabled) => {
    view?.dispatch({
      effects: [
        revealCompartment.reconfigure(enabled ? liveExtensions : []),
        modeCompartment.reconfigure(modeClass(enabled ? "live" : "source")),
      ],
    });
  },
);

watch(
  () => props.dark,
  (dark) => view?.dispatch({ effects: darkCompartment.reconfigure(EditorView.darkTheme.of(dark)) }),
);

/** Latest `loadNote` call; a load superseded while it awaited the flush must
 * not install its (now stale) text. */
let loadToken = 0;

/**
 * Replaces the whole editor state: new document, no undo history, selection
 * at the start of the text (after a byte order mark). `view.setState` (not a dispatch) is what guarantees nothing of the
 * old document can be undone into the new one — a dispatched replacement
 * lands in CodeMirror's history, and Mod-z would then walk the document back
 * to "" or to the previous note's text, which `recordChange` would record as
 * "delete everything" against the loaded base and autosave to disk (C-04,
 * NFR-REL-01). Never route a load through `view.dispatch`.
 */
function replaceState(text: string): void {
  if (!view) return;
  suppressChangeTracking = true;
  try {
    view.setState(
      EditorState.create({ doc: text, selection: { anchor: startOfText(text) }, extensions: buildExtensions(props.livePreview) }),
    );
  } finally {
    suppressChangeTracking = false;
  }
  previewSource.value = view.state.doc;
}

/**
 * Starts editing `path` (content `text`, on-disk hash `baseHash`) — used once
 * per note, when it is opened. Any previous note's edits are flushed to disk
 * first (awaiting an in-flight save too) and the buffer is replaced only once
 * they are safe. Resolves `false`, leaving the previous note untouched, if
 * they could not be saved (stale or refused) or a newer `loadNote` superseded
 * this one: the caller must reconcile (ADR-0016 §4) rather than lose edits.
 */
async function loadNote(text: string, path: string, baseHash: string): Promise<boolean> {
  if (!view) return false;
  const token = ++loadToken;
  cancelSaveTimers();
  if (buffer) {
    const old = buffer;
    // The caller has read this very note from disk: if it was deleted, it is back.
    const cameBack = path === old.path && deleted.value;
    if (cameBack) liftDeletion();
    let recreation: Promise<boolean | undefined> | undefined;
    let written: boolean | undefined;
    let clean: boolean;
    const base = old.baseHash;
    const reported = deletions;
    do {
      // A recreation first, then what is unsent: typing goes on through both waits.
      recreation = recreations.get(old);
      written = recreation ? await recreation : undefined;
      const before = old.baseHash;
      clean = await old.flush(props.ipc);
      // A save that went through: the file is there, however this load ends. A recreation's write is not
      // one of these: it lifts the deletion itself, unless the note was reported gone while it ran.
      if (old === buffer && old.baseHash !== before && deletions === reported) liftDeletion();
      markDirty();
      if (token !== loadToken || !view) return false;
    } while (clean && (old.isDirty || recreations.get(old) !== recreation));
    // Written meanwhile: `text` may be older than what the file holds.
    const moved = old.baseHash !== base;
    if (!clean) {
      if (cameBack && old.isStale) void requestFreshDiff(old); // the merge or the conflict notice
      return false;
    }
    // A deleted note that could not be recreated is on no disk: leaving it would lose it as surely.
    if (deleted.value && written === false) return false;
    if (moved && path === old.path) return true; // the buffer is the newer of the two
    void props.ipc.noteClosed({ path: old.path, base_hash: old.baseHash }).catch(() => undefined);
  }
  const next = new EditorBuffer(path, text, baseHash);
  // The old note's buffer keeps its own: its saves say nothing about this one's changes.
  next.onSend = () => {
    if (buffer === next) cancelMaxAge();
  };
  next.onIoFailure = () => {
    if (buffer === next) retryUnsaved();
  };
  next.onQueuedOutcome = (outcome) => reportSave(next, outcome);
  buffer = next;
  bufferVaultId = props.vaultId ?? null;
  held = [];
  conflict.value = null;
  deleted.value = false;
  notice.value = null;
  comparing.value = null;
  blocked.value = false;
  replaceState(text);
  markDirty();
  // Tells serat-app this pane holds the note at this base, so it emits
  // `note://external-change` for it (ADR-0016 §3).
  void props.ipc.noteOpened({ path, base_hash: baseHash }).catch(() => undefined);
  return true;
}

/**
 * Drops the buffer of a vault that is no longer open, WITHOUT flushing or telling the backend
 * (#80's rule, #151): the switch's `app://closing` handshake has already flushed it, and the old
 * path means nothing in the new vault, so a save here could only land in the wrong vault.
 * The editor returns to its read-only placeholder. No-op without a buffer.
 */
function closeNote(): void {
  if (!view || !buffer) return;
  ++loadToken; // supersede any in-flight loadNote
  cancelSaveTimers();
  void reportIfLost(buffer, deleted.value);
  buffer = null;
  bufferVaultId = null;
  frozen = false; // the placeholder is read-only anyway; the next loadNote starts editable
  held = [];
  conflict.value = null;
  deleted.value = false;
  notice.value = null;
  comparing.value = null;
  blocked.value = false;
  queries.reset(); // the next vault may hold the same path and text
  replaceState("");
  markDirty();
}

/** The one report of a dropped buffer's text: once nothing is writing it any more, what is still unwritten
 * is lost, whether a save failed, never ran or left newer keys behind. */
async function reportIfLost(dropped: EditorBuffer, wasDeleted: boolean): Promise<void> {
  // A note still deleted that no recreation wrote is on no disk, with or without newer typing.
  const unrecreated = (await recreations.get(dropped)) === false && wasDeleted;
  await dropped.settled();
  if (unrecreated || !dropped.composedPending().empty) emit("save-lost", dropped.path);
}

/** Back-compat with the P0 shell's placeholder-content path (no note open
 * yet, or a read failure message) — does not touch the buffer, so it must
 * never be used for real note content; it is a no-op once a buffer exists, and the
 * placeholder it shows is read-only. Like
 * `loadNote` it clears undo history. */
function setText(text: string): void {
  // With a buffer open this would desynchronise the document from its base
  // (and silently discard edits): refuse. Real content goes through `loadNote`.
  if (buffer) return;
  replaceState(text);
}

function getText(): string {
  return view?.state.doc.toString() ?? "";
}

function focus(): void {
  view?.focus();
}

/** Whether something lies over the note: the compare view here, or what the host shows. */
function covered(): boolean {
  return comparing.value !== null || props.covered();
}

/** A row dragged from the tree does what *Insert link* does, where it is dropped (#436). */
const fileDrop = EditorView.domEventHandlers({
  drop(event, v) {
    const carried = event.dataTransfer?.getData(FILE_DRAG);
    if (!carried) return false;
    event.preventDefault();
    let file: Partial<LinkFile> | null;
    try {
      file = JSON.parse(carried) as Partial<LinkFile> | null;
    } catch {
      return true;
    }
    if (typeof file !== "object" || file === null || typeof file.path !== "string" || file.path === "") return true;
    // With no note open, or a read-only one, there is no drop point: *Insert link* says why nothing is written.
    if (!v.state.readOnly) {
      v.dispatch({ selection: { anchor: v.posAtCoords({ x: event.clientX, y: event.clientY }, false) } });
      v.focus();
    }
    emit("drop-file", { path: file.path, note: file.note === true });
    return true;
  },
});

/**
 * *Insert link* (#436; FR-EDT-03): writes a link to `file` at the cursor, once the index has said which form
 * reaches it, and only if the person has done nothing meanwhile and the same note may still be changed (§3.4).
 * `false`: there is no note to write into. A string is why nothing was written, for the status strip.
 */
async function insertLink(file: LinkFile, focus = true): Promise<string | false | null> {
  const into = buffer;
  if (!view || !into || view.state.readOnly) return false;
  const since = watchChoice(view, () => buffer !== into || covered());
  const [reaches] = await reachOf(resolver, into.path, [file]);
  const happened = since();
  if (happened === "moved on" || !view) return null;
  const written = writeLink(file, {}, reaches);
  if ("refused" in written) return refusalLine(written.refused, linkName(file));
  if (happened === "outside") return changedLine(linkName(file));
  const change = view.state.replaceSelection(linkMarkup(written.inner, file));
  view.dispatch({ ...change, scrollIntoView: true, userEvent: "input" });
  if (focus) view.focus();
  return null;
}

/** Puts the cursor at `offset` (a document offset) and scrolls it into view (jump-to-block). */
/** `focus: false` for a jump nobody is waiting on at the keyboard (a finished download). `scrollTo` is what
 * to bring into view when it is not the cursor's own line (a block named from the line after it). */
function revealOffset(offset: number, focus = true, scrollTo = offset): void {
  if (!view) return;
  const clamp = (pos: number): number => Math.max(0, Math.min(pos, view!.state.doc.length));
  view.dispatch({ selection: { anchor: clamp(offset) }, effects: EditorView.scrollIntoView(clamp(scrollTo), { y: "center" }) });
  if (focus) view.focus();
}

async function triggerSave(): Promise<SaveOutcome | null> {
  return performSave(true);
}

const isDirty = computed(() => dirty.value);

defineExpose({
  setText,
  getText,
  focus,
  insertLink,
  revealOffset,
  loadNote,
  /** The disk version the buffer is a patch against: not the one `loadNote` was given if it kept the buffer. */
  baseHash: () => buffer?.baseHash ?? null,
  closeNote,
  unsafeToClose,
  thaw,
  triggerSave,
  compareWithDisk,
  isDirty,
  conflict,
  /** The live `EditorView`, for running registry commands from the palette. */
  getView: () => view,
  onlineEmbedAtCaret: () => (view ? onlineEmbedAtCaret(view) : null),
  undo: () => view && undo(view),
  redo: () => view && redo(view),
});
</script>

<template>
  <div class="serat-editor-surface" data-testid="serat-editor">
    <div ref="host" class="cm-editor-host" :inert="underCompare"></div>
    <div
      v-if="conflict && !minimised"
      class="serat-external-notice"
      role="status"
      tabindex="0"
      :inert="underCompare"
      data-testid="external-conflict"
      @keydown.esc.stop.prevent="minimised = true"
    >
      <span>This note changed on disk and your unsaved edits overlap the change. Nothing has been discarded.</span>
      <button type="button" data-testid="keep-mine" @click="keepMine">Keep mine</button>
      <button type="button" data-testid="take-theirs" @click="takeTheirs">Take theirs</button>
      <button type="button" data-testid="compare" @click="compareExternal">Compare</button>
    </div>
    <button
      v-else-if="conflict"
      type="button"
      class="serat-external-dot"
      :inert="underCompare"
      title="External change pending \u2014 click to review"
      aria-label="External change pending \u2014 click to review"
      data-testid="external-dot"
      @click="minimised = false"
    ></button>
    <div v-else-if="notice" class="serat-external-notice" role="status" data-testid="external-notice">{{ notice }}</div>
    <ExternalCompare
      ref="compareView"
      v-if="comparing"
      :path="comparing.path"
      :mine="comparing.mine"
      :disk="comparing.disk"
      :resolvable="comparing.resolvable && !!conflict"
      @close="comparing = null"
      @keep-mine="resolveFromCompare(keepMine)"
      @take-theirs="resolveFromCompare(takeTheirs)"
    />
    <Preview
      v-if="!livePreview"
      class="serat-editor-split-preview"
      :inert="underCompare"
      :source="previewSource"
      :embeds="previewEmbeds"
      @wikilink-click="(t) => emit('wikilink-click', t)"
      @external-link-click="(u) => emit('external-link-click', u)"
    />
  </div>
</template>

<style scoped>
.serat-external-notice {
  position: absolute;
  top: 0;
  right: 0;
  z-index: 2;
  display: flex;
  gap: 0.5em;
  align-items: center;
  padding: 4px 10px;
  border: 1px solid var(--serat-border-hairline);
  background: var(--serat-surface-overlay);
  box-shadow: var(--serat-elevation-overlay);
  font-size: 0.9em;
}
.serat-external-dot {
  position: absolute;
  top: 6px;
  right: 6px;
  z-index: 2;
  width: 12px;
  height: 12px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: var(--serat-accent-secondary);
  cursor: pointer;
}
.serat-editor-surface {
  position: relative;
  display: flex;
  flex: 1 1 auto;
  min-height: 0;
  width: 100%;
}
.cm-editor-host {
  flex: 1 1 50%;
  min-width: 0;
}
.serat-editor-split-preview {
  flex: 1 1 50%;
  min-width: 0;
  overflow: auto;
  /* #170, NFR-PRF-02: the pane is sized by the flex row (explicit basis, stretched height), never by its ~10k
   * rendered descendants, so strict containment is safe and keeps hit-test/layout/paint of the editor keystroke
   * from walking the preview subtree. Its own scrolling is unaffected (overflow:auto clips to the same box). */
  contain: strict;
  border-left: 1px solid var(--serat-border-hairline);
}
</style>
