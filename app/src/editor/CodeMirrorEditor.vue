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

import { autocompletion } from "@codemirror/autocomplete";
import { historyField, isolateHistory, redo, undo } from "@codemirror/commands";
import { ChangeSet, Compartment, type EditorSelection, EditorState, type Extension, Prec, type Text, Transaction } from "@codemirror/state";
import { EditorView, placeholder } from "@codemirror/view";

import type { CommandRegistry } from "@/editor/commands";
import { buildEditorExtensions, createEditorCommandRegistry, detectPlatform, editorScrollExtensions } from "@/editor/codemirrorSetup";
import { EditorBuffer, type SaveOutcome } from "@/editor/buffer";
import { seratMarkdown, unparsed } from "@/editor/markdownLanguage";
import Preview from "@/editor/Preview.vue";
import ExternalCompare, { type CompareReport } from "@/editor/ExternalCompare.vue";
import { getActivePinia } from "pinia";
import { blockWidgetsExtension, embedHost, onlineEmbedAtCaret, refreshEmbeds } from "@/editor/blockWidgets";
import type { EmbedHost } from "@/hydrate/onlineEmbed";
import type { PreviewEmbeds } from "@/editor/Preview.vue";
import { useHydrationStore } from "@/stores/hydration";
import { minimalReplacement, patchesToChangeSet, planExternal, externalChangeSet } from "@/editor/reconcile";
import { textFromString } from "@/editor/patches";
import { byteOrderMark, fromDisk, newMarkFirst, startOfText } from "@/editor/byteOrderMark";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ClosingCancelled } from "@/ipc/generated/ClosingCancelled";
import type { NotSavedCause } from "@/save/switchRefusalText";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import { LinkResolver } from "@/editor/linkResolver";
import { linkExtensions } from "@/editor/links";
import { linkKey, parseLinkInner, refreshLinks } from "@/editor/linkState";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import { followExtensions, installDoubleClickGuard, linkAt, setArrival, type FollowHost, type LinkRef } from "@/editor/follow";
import { focusQueryResult, queryHost, type QueryHost } from "@/editor/queryBlock";
import { chordMatches } from "@/editor/commands";
import { QueryRunner } from "@/editor/queryRunner";
import { defaultQueryIpc, type QueryIpcAdapter } from "@/ipc/queryAdapter";
import { revealMarkersPlugin } from "@/editor/reveal";
import { adoptEditorStyles } from "@/editor/editorStyles";
import { modeClass, typographyExtensions } from "@/editor/typography";
import { syntaxTree, syntaxTreeAvailable } from "@codemirror/language";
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
    /** `false` = no vault open (after a failed open): every event is dropped, whatever its id. */
    vaultOpen?: boolean;
    /** The app-wide command registry (architecture.md §9.3). The editor adds its commands to
     * it for as long as it is mounted, so the palette lists them; a private one when absent. */
    commands?: CommandRegistry;
    /** Moves with every open the host starts, finished or not: a link's answer from before it is dropped. */
    openGeneration?: () => number;
  }>(),
  { livePreview: true, dark: false, vaultId: null, vaultOpen: true, ipc: () => defaultEditorIpc, linkIpc: () => defaultLinkIpc, queryIpc: () => defaultQueryIpc },
);

const emit = defineEmits<{
  "save-outcome": [outcome: SaveOutcome];
  /** A note the editor dropped (vault switch) still held unwritten text once its saves ended: it is lost. */
  "save-lost": [path: string];
  "dirty-changed": [dirty: boolean];
  "toggle-live-preview": [];
  /** Whether the open note is shown whole as plain text (#398); `opening` counts the notes shown. */
  "plain-text": [{ shown: boolean; opening: number }];
  /** A Markdown link or address was followed, as written: the host says what it is and opens it, or not. */
  "external-link-click": [url: string];
  /** A web link in a widget or the preview gained (its address) or lost (null) the keyboard. */
  "link-focus": [href: string | null];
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
  /** `app://closing` came: the editor is read-only and flushing. */
  "closing-started": [];
  /** The switch that asked was refused: the editor writes again. */
  "closing-cancelled": [];
  /** Whether the note holds anything that is not safely on disk: typed, deleted there, or in conflict. */
  "unsafe-changed": [unsafe: boolean];
  /** The editor read the file for the open note: a read the host began before it may be older. */
  "buffer-touched": [];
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
/** Where the split preview is to stand: set by a followed link, cleared by another note. */
const previewPlace = shallowRef<{ subpath: string | null } | null>(null);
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
    // recreates it, never an idle or blur trigger. Not during a switch either: once the new vault is installed, a
    // write of this path would create the old note there.
    if (!explicit || frozen) return null;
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
  if (outcome.kind === "saved") {
    blocked.value = false;
    dropFalseConflict(started);
    void register(started);
  }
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
  // The deletion ends the conflict and closes the compare view, so that neither covers its notice (#434).
  conflict.value = null;
  comparing.value = null;
  flash.value = null;
  blocked.value = false; // the notice says where the text stands: nothing of a refused save is left to compare
}

/** How many deletions have been lifted, to know of a recreation that came during a call. */
let lifts = 0;

/** The file is there again: the buffer is an ordinary one, to be matched with it. */
function liftDeletion(): void {
  if (!deleted.value) return;
  lifts += 1;
  deleted.value = false;
  flash.value = null;
}
/** A passing message in the notice’s place. */
const flash = ref<string | null>(null);
const DELETED_NOTICE = "This note was deleted on disk. Your text is kept; save to recreate it.";
/** The deletion’s notice is read off the state, so that no passing message can take its place (#411). */
const notice = computed(() => (deleted.value ? DELETED_NOTICE : flash.value));
/** The conflict notice folded into a brass dot (`Esc` on the focused card); the conflict stays pending. */
const minimised = ref(false);
/** The in-place diff (the "Comparing" state of external-change-notice.md). */
const comparing = ref<{ path: string; mine: string; disk: string; hash: string; resolvable: boolean } | null>(null);
/** The newest hash of the file learnt of, to be held against the one of the text under *On disk* (#434). */
const diskSeen = ref<string | null>(null);
/** What the view's second row has to say once: after *Show newer text*, or a read that failed. */
const compareReport = ref<CompareReport | null>(null);
let compareReports = 0;
function reportCompare(kind: CompareReport["kind"]): void {
  compareReport.value = { kind, seq: ++compareReports };
}
/** The file changed again under the view: it keeps the text it shows, and holds the choices. */
const heldNewer = computed(() => {
  const shown = comparing.value;
  if (!shown) return false;
  if (shown.resolvable) return conflict.value !== null && conflict.value.newHash !== shown.hash;
  return diskSeen.value !== null && diskSeen.value !== shown.hash;
});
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
  compareReport.value = null;
  const at = document.activeElement; // asked before the view is taken out of the page
  if (at && at !== document.body && !(compareView.value?.$el as HTMLElement | undefined)?.contains(at)) return;
  await nextTick(); // the note takes no focus until it is no longer inert
  view?.focus();
});
/** A refused save that nothing explains: `request_external_diff` itself failed. */
const blocked = ref(false);
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

watch(blocked, (v) => emit("save-blocked", v));
// A conflict explains the refusal: the *Not saved* line with its *Compare* is for when nothing does.
watch(conflict, (c) => {
  if (c) blocked.value = false;
});
watch(
  conflict,
  (c) => {
    if (c) diskSeen.value = c.newHash;
  },
  { flush: "sync" },
);
watch(conflict, (c, was) => {
  if (c && !was) minimised.value = false; // a fresh conflict shows the full notice
  if (!c) {
    minimised.value = false;
    if (comparing.value?.resolvable) comparing.value = null;
  }
});

/** Opens or replaces the conflict. One whose new hash is the buffer's base is none: the disk holds what the buffer
 * is a patch against, so there is nothing to choose, and a choice made later would take older text (#456). */
function raiseConflict(b: EditorBuffer, c: ExternalConflict): void {
  if (c.newHash === b.baseHash) resumeAfterDiskMatches(b);
  else conflict.value = c;
}

/** The same for a conflict already open when a save or a recreation moves the base under it. */
function dropFalseConflict(b: EditorBuffer): void {
  if (b === buffer && conflict.value?.newHash === b.baseHash) resumeAfterDiskMatches(b);
}

/** A choice could not read the file: said in the notice, which covers the status line. Cleared at the next press,
 * by a further change or the conflict's end, and when the notice is minimised. */
const READ_FAILED = "Serat could not read the file on disk. Nothing was changed.";
const readFailed = ref(false);
watch(conflict, () => (readFailed.value = false));
watch(minimised, (folded) => {
  if (folded) readFailed.value = false;
});

/** A short status line that clears itself (confirmations, "disk matches again"). */
function flashNotice(text: string): void {
  if (noticeTimer) clearTimeout(noticeTimer);
  flash.value = text;
  noticeTimer = setTimeout(() => {
    noticeTimer = null;
    if (flash.value === text) flash.value = null;
  }, NOTICE_MS);
}

watch(
  () => dirty.value || deleted.value || conflict.value !== null,
  (unsafe) => emit("unsafe-changed", unsafe),
);

const DISK_MATCHES = "The file on disk matches your last save again; nothing to compare.";

/** The disk equals the base again: the stale block is lifted, and a dirty buffer must resume saving
 * (otherwise it sits unsaved until the next keystroke). */
function resumeAfterDiskMatches(b: EditorBuffer): void {
  b.clearStale();
  blocked.value = false;
  conflict.value = null;
  comparing.value = null;
  markDirty();
  if (b.isDirty) scheduleAutosave();
  flashNotice(DISK_MATCHES);
  void register(b);
}

// ---------------------------------------------------------------------------
// Registration (ADR-0016 §3, "A refused registration"; task #391)
// ---------------------------------------------------------------------------

/** Buffers serat-app holds open: their notes are watched for changes on disk. */
const registered = new WeakSet<EditorBuffer>();
const registering = new WeakSet<EditorBuffer>();
const REGISTER_CALLS = 3;

/** A refused save, a conflict or a deletion is being handled, or nothing may be changed: leave the note be. */
function registrationHeld(b: EditorBuffer): boolean {
  return b.isStale || conflict.value !== null || deleted.value || frozen;
}

let registerTimer: ReturnType<typeof setTimeout> | null = null;
let unmounted = false;

function cancelRegisterRetry(): void {
  if (registerTimer) clearTimeout(registerTimer);
  registerTimer = null;
}

/** A registration that failed on I/O, or found no file, is tried again with no key pressed, on the pace of a failed
 * save (#444). Nothing is asked during a vault switch; `thaw` registers when one is refused. */
function retryRegistration(b: EditorBuffer): void {
  cancelRegisterRetry();
  if (unmounted) return;
  registerTimer = setTimeout(() => {
    registerTimer = null;
    if (!frozen) void register(b);
  }, AUTOSAVE_MAX_AGE_MS);
}

/** Tells serat-app this pane holds the note at its base, so that it emits `note://external-change` for it. Every
 * decision is taken after the last wait, in the same turn, so that nothing typed or saved meanwhile is missed. */
async function register(b: EditorBuffer): Promise<void> {
  if (b !== buffer || registered.has(b) || registering.has(b)) return;
  registering.add(b);
  try {
    for (let calls = 0; calls < REGISTER_CALLS; calls += 1) {
      const sent = b.baseHash;
      // What is known of the file when it is asked about: a later report or recreation outranks the answer.
      const reported = deletions;
      const lifted = lifts;
      let refusal: unknown = null;
      try {
        await props.ipc.noteOpened({ path: b.path, base_hash: sent });
      } catch (error) {
        refusal = error ?? new Error("refused");
      }
      await b.settled();
      if (b !== buffer) return;
      if (refusal === null) {
        if (b.baseHash === sent) {
          registered.add(b);
          // Found again, with the very bytes of the base: the note is back.
          if (deleted.value && deletions === reported) {
            liftDeletion();
            resumeAfterDiskMatches(b);
          }
          return;
        }
        // serat-app counts the opens: released, then asked again with the base there is now.
        await props.ipc.noteClosed({ path: b.path, base_hash: sent }).catch(() => undefined);
        if (b !== buffer) return;
      }
      const kind = errorKind(refusal);
      if (kind === "io") {
        retryRegistration(b);
        return;
      }
      if (kind === "not_found") {
        if (b.baseHash !== sent || lifts !== lifted) continue; // written meanwhile: ask again
        // Deleted before it was watched, so that nothing else will say it: the path of a reported deletion.
        if (!deleted.value) markDeleted();
        retryRegistration(b); // so that its return is seen as well
        return;
      }
      // Any other answer to a note held as deleted (online only by now, say): go on looking.
      if (deleted.value && kind !== "stale_hash") retryRegistration(b);
      // Back, with other bytes.
      if (kind === "stale_hash" && deletions === reported) {
        liftDeletion();
        // A refused save that no conflict explains: none will run to ask for the difference, so it is asked for
        // here, whether or not there was a deletion (ADR-0016 §3, *What a refusal means*).
        if (b.isStale && conflict.value === null && !frozen) {
          const told = await requestFreshDiff(b);
          if (b !== buffer) return;
          if (!told) retryRegistration(b); // the question failed, or the file has gone again
          else if (!registrationHeld(b)) continue; // explained without a conflict: still to be registered
          return;
        }
      }
      if (registrationHeld(b)) return;
      if (b.baseHash !== sent) continue; // the editor's own save moved it
      if (kind !== "stale_hash") return;
      // The file changed after it was read.
      let file;
      try {
        file = await props.ipc.readFile({ path: b.path });
      } catch (error) {
        // Not for a note that has left the editor: there is one clock, and it may be the next note's.
        if (b === buffer && (errorKind(error) === "io" || errorKind(error) === "not_found")) retryRegistration(b);
        return;
      }
      await b.settled();
      if (b !== buffer || registrationHeld(b)) return;
      emit("buffer-touched");
      if (b.baseHash !== sent || file.hash === b.baseHash) continue;
      if (!b.matchesBase) {
        // serat-app holds no bytes of this base, so there is no difference to ask for: the user chooses.
        conflict.value = { change: null, newHash: file.hash };
        flash.value = null;
        return;
      }
      // Nothing unsaved: the file's text is taken in place, outside the undo history.
      const change = minimalReplacement(b.baseText.toString(), textFromString(file.text).toString());
      const external = ChangeSet.of(change, b.baseText.length);
      // A word deleted and typed again leaves changes recorded over an unchanged document.
      dispatchExternal(external);
      b.adoptExternal(external, file.hash, null);
      markDirty();
    }
  } finally {
    registering.delete(b);
  }
}

function onWindowFocus(): void {
  if (buffer) void register(buffer);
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
  readFailed.value = false; // the file has changed again
  diskSeen.value = change.new_hash; // at once: a choice pressed from here on must not act on older text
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

/** The question about the difference that is out for a buffer, so that a vault switch can wait for its answer. */
const diffQuestions = new WeakMap<EditorBuffer, Promise<unknown>>();
/** How long a switch waits for that answer: one that never comes holds nothing up. */
const QUESTION_WAIT_MS = 5_000;
/** Resolves `true` when the answer shows the file is there, `false` when it is not or nothing was learnt. */
function requestFreshDiff(b: EditorBuffer, askAgain = true): Promise<boolean> {
  const asked = askFreshDiff(b, askAgain);
  diffQuestions.set(b, asked);
  const over = (): void => void (diffQuestions.get(b) === asked && diffQuestions.delete(b));
  void asked.then(over, over);
  return asked;
}
async function askFreshDiff(b: EditorBuffer, askAgain: boolean): Promise<boolean> {
  const sent = b.baseHash;
  let answer: ExternalChange | null;
  try {
    answer = await props.ipc.requestExternalDiff({ path: b.path, base_hash: sent });
  } catch (error) {
    if (b !== buffer) return false;
    if (errorKind(error) === "stale_hash") {
      const current = (error as { current_hash: string }).current_hash;
      // The editor's own save may be what moved the file (ADR-0016 §3, the look before any conflict).
      await b.settled();
      if (b !== buffer) return false;
      liftDeletion();
      if (current === b.baseHash) {
        resumeAfterDiskMatches(b);
        return true;
      }
      if (b.baseHash !== sent && askAgain) return requestFreshDiff(b, false);
      // serat-app no longer holds the base bytes: no guess, conflict path (§2).
      conflict.value = { change: null, newHash: current };
      return true;
    } else if (b.isStale && conflict.value === null && !deleted.value) {
      // The request failed outright after a refused save: nothing explains the refusal, so say so
      // (persistently) rather than sit at "Unsaved" with no indication (editor.md, StaleHash).
      blocked.value = true;
    }
    // The newer state could not be asked for: the compare view must still say that there is one.
    const shown = comparing.value;
    if (shown?.resolvable && conflict.value && diskSeen.value !== null && diskSeen.value !== conflict.value.newHash) {
      raiseConflict(b, { change: null, newHash: diskSeen.value });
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
    raiseConflict(b, { change: null, newHash: answer.new_hash });
    return true;
  }
  applyChange(b, answer);
  return true;
}

function applyChange(b: EditorBuffer, change: Extract<ExternalChange, { kind: "changed" }>): void {
  // It would change the document and the base: held, as during a save, until the switch is refused.
  if (frozen) {
    held.push(change);
    return;
  }
  let external;
  try {
    external = externalChangeSet(b.baseText, change.edits);
  } catch {
    raiseConflict(b, { change: null, newHash: change.new_hash }); // unusable positions: no merge on guessed coordinates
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
      flash.value = null;
      raiseConflict(b, { change, newHash: change.new_hash });
      return;
  }
  conflict.value = null;
  blocked.value = false; // the difference is in the text: the refusal is explained
  markDirty();
  if (b.isDirty) scheduleAutosave();
}

/** The disk text behind a conflict: derived from the edit script when there is
 * one, else read (and verified) from disk. */
async function diskTextFor(b: EditorBuffer, c: ExternalConflict): Promise<{ text: string; hash: string } | null> {
  // Only over the base they were made against: a save or a recreation answered since has moved it, and the same
  // positions would then name other text (#454).
  if (c.change && c.change.base_hash === b.baseHash) {
    try {
      return { text: externalChangeSet(b.baseText, c.change.edits).apply(b.baseText).toString(), hash: c.newHash };
    } catch {
      /* fall through to a read */
    }
  }
  let file;
  try {
    file = await props.ipc.readFile({ path: b.path });
  } catch {
    if (b === buffer) readFailed.value = true;
    return null;
  }
  if (frozen || b !== buffer) return null; // the answer is dropped, and the conflict stays open
  if (file.hash !== c.newHash) {
    // The disk moved again while the notice was up: ask for a fresh diff. The choice stays until that is answered.
    raiseConflict(b, { change: null, newHash: file.hash });
    if (conflict.value) await requestFreshDiff(b);
    return null;
  }
  return { text: file.text, hash: file.hash };
}

type DiskText = { text: string; hash: string };

/** A change reported while an answer was awaited is newer than that answer (#434): the conflict stays at it, so
 * that the view holds the choices over the older text. `seen` is `diskSeen` from before the wait. */
function reportedSince(seen: string | null, answered: string): boolean {
  const newest = diskSeen.value;
  if (newest === null || newest === seen || newest === answered) return false;
  if (buffer && conflict.value && conflict.value.newHash !== newest) {
    raiseConflict(buffer, { change: null, newHash: newest });
  }
  return true;
}

/** *Keep mine* (§4): re-base the buffer onto the disk version. The edit script
 * from disk to the buffer is computed in Rust by `rebase_buffer`; adopting the
 * disk hash over the old-base ChangeSet would corrupt the file.
 *
 * `shown` is the text under *On disk* when the choice is made in the compare view: it acts on that text and no
 * other. Resolves `true` when it was carried out. */
async function keepMine(shown?: DiskText): Promise<boolean> {
  readFailed.value = false;
  const b = buffer;
  const c = conflict.value;
  if (!b || !c || !view || frozen) return false;
  const disk = shown ?? (await diskTextFor(b, c));
  if (!disk || b !== buffer || !view || frozen) return false;
  let patches;
  let sent;
  do {
    sent = view.state.doc;
    try {
      patches = await props.ipc.rebaseBuffer({ path: b.path, disk_hash: disk.hash, buffer: sent.toString() });
    } catch (error) {
      // About a note no longer here: nothing of it may show on the next one.
      if (b !== buffer || frozen) return false;
      if (errorKind(error) === "stale_hash") {
        // The conflict stays, so that the choice does, and the view with it takes the newer state (#434, #456).
        const current = (error as { current_hash: string }).current_hash;
        if (shown) diskSeen.value = current;
        else raiseConflict(b, { change: null, newHash: current });
        if (conflict.value) await requestFreshDiff(b);
      } else if (shown) reportCompare("read-disk");
      else readFailed.value = true;
      return false;
    }
    if (b !== buffer || !view || frozen) return false;
  } while (view.state.doc !== sent); // typed meanwhile: the patches are asked for the text there is now
  b.rebaseOnto(disk.text, disk.hash, patchesToChangeSet(textFromString(disk.text), patches));
  conflict.value = null;
  blocked.value = false;
  markDirty();
  if (b.isDirty) scheduleAutosave();
  flashNotice("Keeping your version \u2014 the external change will be replaced when you save.");
  void register(b);
  return true;
}

/** *Take theirs* (§4): replace the buffer in one history-recorded transaction,
 * so undo brings back what was typed. Trimmed to the changed middle so a cursor
 * outside it stays put. */
async function takeTheirs(shown?: DiskText): Promise<boolean> {
  readFailed.value = false;
  const b = buffer;
  const c = conflict.value;
  if (!b || !c || !view || frozen) return false;
  const disk = shown ?? (await diskTextFor(b, c));
  if (!disk || b !== buffer || !view || frozen) return false;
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
  void register(b);
  return true;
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
      const current = (error as { current_hash: string }).current_hash;
      await b.settled();
      if (b !== buffer) return null;
      if (current !== b.baseHash) return { change: null, newHash: current };
      conflict.value = null;
      resumeAfterDiskMatches(b);
      return null;
    }
    return c;
  }
  if (b !== buffer) return null;
  if (answer === null) {
    // A change reported while this was asked is newer than "nothing differs".
    if (diskSeen.value !== null && diskSeen.value !== b.baseHash) return c;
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
  readFailed.value = false;
  const b = buffer;
  const c0 = conflict.value;
  if (!b || !c0 || !view) return;
  diskSeen.value = null;
  const c = await refreshConflict(b, c0);
  if (!c || b !== buffer || !view) return;
  if (!reportedSince(null, c.newHash)) raiseConflict(b, c);
  if (!conflict.value) return; // merged meanwhile, or the disk matches the base: nothing left to compare
  const seen = diskSeen.value;
  const disk = await diskTextFor(b, c);
  if (!disk || b !== buffer || !view) return;
  reportedSince(seen, disk.hash);
  if (!conflict.value) return;
  const mine = view.state.doc.toString();
  emit("compare-external", { path: b.path, mine, disk: disk.text });
  comparing.value = { path: b.path, mine, disk: disk.text, hash: disk.hash, resolvable: true };
}

/** *Compare* from the persistent "Not saved - file changed on disk" line: there is no conflict to
 * resolve, only a refused save, so read the disk and show both (inspection only). */
async function compareWithDisk(): Promise<void> {
  const b = buffer;
  if (!b || !view) return;
  diskSeen.value = null;
  try {
    const file = await props.ipc.readFile({ path: b.path });
    if (b !== buffer || !view) return;
    const mine = view.state.doc.toString();
    emit("compare-external", { path: b.path, mine, disk: file.text });
    comparing.value = { path: b.path, mine, disk: file.text, hash: file.hash, resolvable: false };
  } catch {
    flashNotice("Could not read the file on disk to compare.");
  }
}

async function resolveFromCompare(action: (shown: DiskText) => Promise<boolean>): Promise<void> {
  const shown = comparing.value;
  if (!shown || frozen) return; // the buttons do nothing during a switch
  // Asked of the hashes and not of the button's look: the press may land as the change arrives (#434).
  if (heldNewer.value || (diskSeen.value !== null && diskSeen.value !== shown.hash)) return;
  if (await action({ text: shown.disk, hash: shown.hash })) comparing.value = null;
}

let showingNewer = false;
/** *Show newer text*: reads the file and redraws the view in place. Nothing is chosen or changed by it. */
async function showNewer(): Promise<void> {
  const b = buffer;
  const shown = comparing.value;
  if (!b || !shown || !view || frozen || showingNewer) return;
  showingNewer = true;
  try {
    const seen = diskSeen.value;
    let file;
    try {
      file = await props.ipc.readFile({ path: b.path });
    } catch {
      if (comparing.value === shown) reportCompare("read-newer");
      return;
    }
    if (b !== buffer || comparing.value !== shown || !view || frozen) return;
    // A newer change was reported while the file was read: what was read is shown, and stays the older text.
    const older = reportedSince(seen, file.hash);
    if (comparing.value !== shown) return; // the newer report was of the last save: the view has closed
    if (!older) {
      // Not for the view from the *Not saved* line: a change that was merged under it also leaves the base at the
      // disk's text, and that view is there to show it.
      if (shown.resolvable && file.hash === b.baseHash) {
        resumeAfterDiskMatches(b); // back at the last save: nothing to compare
        return;
      }
      diskSeen.value = file.hash;
      // A change not reported yet: the choices are to act on what is now shown.
      if (shown.resolvable && conflict.value && conflict.value.newHash !== file.hash) {
        conflict.value = { change: null, newHash: file.hash };
      }
    }
    comparing.value = { ...shown, mine: view.state.doc.toString(), disk: file.text, hash: file.hash };
    if (!older) reportCompare("shown");
  } finally {
    showingNewer = false;
  }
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
    dropFalseConflict(b); // a difference answered before this reply may be of the very text just written (#456)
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
  },
);

/** The newest `app://closing` seen and the newest one cancelled. Attempts rise through the process. */
let closingAttempt = 0;
let cancelledAttempt = 0;
/** What the check of the newest attempt found, for the message of a refused switch. */
let closingCheck: { attempt: number; cause: NotSavedCause | null } | null = null;

/** Why the open note is not safely on disk, or `null` when it is. */
function notSavedCause(): NotSavedCause | null {
  const b = buffer;
  if (!b) return null;
  if (deleted.value) return b.matchesBase ? "deleted" : "deleted-typed";
  if (conflict.value !== null) return "conflict";
  if (b.isSaving) return "pending";
  if (b.matchesBase) return null;
  // Refused, and the disk not yet asked why: nothing says the note cannot be written.
  if (b.isStale && diffQuestions.has(b)) return "comparing";
  return b.lastSaveFailed ? "unwritable" : "pending";
}

/** Every `app://closing` is answered, whatever vault it names: only the open vault is closed, so the question is
 * about this page, and a reloaded page may hold an old id (architecture §3.1.1 item 6). */
async function onClosing(closing: AppClosing): Promise<void> {
  if (closing.attempt <= closingAttempt) return; // once per attempt
  const attempt = (closingAttempt = closing.attempt);
  closingCheck = null;
  freeze(); // from here to the adoption nothing changes the note (#151)
  emit("closing-started");
  const over = (): boolean => cancelledAttempt >= attempt || closingAttempt !== attempt;
  let saved = false;
  try {
    cancelSaveTimers();
    const b = buffer;
    if (b && !deleted.value) {
      // Awaits an in-flight save, then issues the coalesced remainder. A save that does not go through leaves
      // the buffer dirty and untouched (C-04: never re-serialised). No deadline race: never an ack while a
      // save is in flight, which would end the core's wait and refuse it. A switch that reaches the deadline
      // is refused, and this flush then starts no further save.
      // Reported as any save: a failed one has its line, and a late success takes an earlier line away.
      await b.flush(props.ipc, over, (outcome) => reportSave(b, outcome)).catch(() => false); // a throw is "not saved"
      markDirty();
    }
    // A note deleted on disk is never recreated here (only the save command does, ADR-0016 §4).
    const cause = notSavedCause();
    saved = cause === null;
    if (!over()) closingCheck = { attempt, cause };
  } finally {
    try {
      await props.ipc.flushAck({ vault_id: closing.vault_id, attempt, saved });
    } catch {
      /* never fails by contract; if the transport does, the core's bound is the backstop */
    }
  }
}

/** `app://closing-cancelled`: it alone makes the editor writable again, and only for the newest attempt. */
function onClosingCancelled(cancelled: ClosingCancelled): void {
  if (cancelled.attempt !== closingAttempt || cancelled.attempt <= cancelledAttempt) return;
  cancelledAttempt = cancelled.attempt;
  thaw();
  // "The caret stays" (editor.md): the focus goes back, unless something else has taken it meanwhile.
  if (hadFocus && (document.activeElement === null || document.activeElement === document.body)) view?.focus();
  emit("closing-cancelled");
}

/** What a refused switch is to say of the open note, or `null` when by now everything is saved. */
function switchRefusal(): { path: string; cause: NotSavedCause } | null {
  const now = notSavedCause();
  if (!buffer || now === null) return null;
  const found = closingCheck?.attempt === closingAttempt ? closingCheck.cause : null;
  // A save refused as stale is a conflict only once the disk has been asked: by then there is a notice to point at.
  return { path: buffer.path, cause: now === "conflict" ? now : (found ?? now) };
}

function scheduleAutosave(): void {
  if (frozen) return; // the closing flush is the save; `thaw` starts the timers again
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
const MAX_LINK_TARGETS = 1000;
/** The split preview asks for its files one by one: those of one turn go in one `resolve_links` call, else a note
 * with 200 files it does not find sends 200 at every index change (#452). */
let asking: { source: string; targets: string[]; answers: Promise<Map<string, LinkResolution>> } | null = null;
function resolveTogether(source: string, target: string): Promise<LinkResolution | undefined> {
  // A full call begins another: the backend answers the first 1,000 targets only (`MAX_LINK_TARGETS`).
  if (asking?.source !== source || asking.targets.length >= MAX_LINK_TARGETS) {
    const targets: string[] = [];
    const answers = Promise.resolve().then(async () => {
      if (asking?.targets === targets) asking = null;
      return new Map((await resolver.resolve(source, targets)).map((a) => [linkKey(a.target), a]));
    });
    asking = { source, targets, answers };
  }
  asking.targets.push(target);
  return asking.answers.then((answers) => answers.get(linkKey(target)));
}
const previewEmbeds: PreviewEmbeds | undefined = embeds
  ? {
      host: embeds,
      resolve: async (target) => {
        const source = buffer?.path;
        const answer = source ? await resolveTogether(source, target) : undefined;
        // Before the index is ready the answer knows notes only (`via: "tree"`): no file is not yet an answer.
        return answer?.path ?? (answer && answer.via !== "tree" ? null : undefined);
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
/** For the split preview: it asks again about the files it has not found. */
const indexRevision = ref(0);
let indexReady = false;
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
    openLink: (target) => void followWiki(target, false, (path, subpath) => emit("open-note", path, subpath)),
  },
};

/** Only the latest follow counts: an earlier one that answers late moves nothing. */
let followSeq = 0;

/** Resolves a wikilink written in the open note and hands the host what it leads to (FR-EDT-03, FR-NAV-04). */
async function followWiki(
  target: string,
  isEmbed: boolean,
  found?: (path: string, subpath: string | null) => void,
  onNothing?: () => void,
): Promise<void> {
  const from = buffer;
  const source = from?.path ?? null;
  const opens = props.openGeneration?.();
  const seq = ++followSeq;
  const { note, subpath } = parseLinkInner(target);
  // `[[#Heading]]` names the note it is written in: nothing to ask.
  const here = note === "" && subpath !== null ? source : null;
  const [answer] = here === null && source ? await resolver.resolve(source, [target]) : [];
  // Another follow, a note opened meanwhile or still being read, or a vault switch has the pane.
  // The links of a note under the compare view do nothing (it is inert, but a gesture can have preceded it).
  if (seq !== followSeq || buffer !== from || props.openGeneration?.() !== opens || frozen || comparing.value) return;
  const path = here ?? answer?.path ?? null;
  if (path !== null && found) return found(path, subpath);
  emit("follow-link", {
    target,
    subpath,
    path,
    subpathFound: answer?.subpath_found ?? null,
    isEmbed,
    ...(source !== null && here === null && !answer ? { failed: true } : {}),
    // Before the index is ready the answer knows notes only.
    ...(answer && path === null && answer.via === "tree" && /\.(?!md$)[a-z0-9]{1,8}$/i.test(note) ? { notesOnly: true } : {}),
  });
  if (answer && path === null) onNothing?.();
}

const followHostForEditor: FollowHost = {
  mac: detectPlatform() === "mac",
  getPath: () => buffer?.path ?? null,
  resolve: (from, targets) => resolver.resolve(from, targets),
  follow: (ref: LinkRef, onNothing) => {
    if (ref.kind === "wiki") void followWiki(ref.target, ref.isEmbed, undefined, onNothing);
    else if (!comparing.value) emit("external-link-click", ref.address);
  },
  focused: (href) => emit("link-focus", href),
};
let unlistenExternal: (() => void) | null = null;
let unlistenClosing: (() => void) | null = null;
let unlistenCancelled: (() => void) | null = null;

export interface FollowLinkTarget {
  /** As written, minus brackets and `|display`. */
  target: string;
  /** The `#Heading` / `^id` part, if any. */
  subpath: string | null;
  /** Resolved vault path, or null if unresolved. */
  path: string | null;
  subpathFound: boolean | null;
  isEmbed: boolean;
  /** The request was not answered. */
  failed?: boolean;
  /** A file that was looked for before the index was ready, when only notes are known. */
  notesOnly?: boolean;
}

/** The key now going down repeats. A keymap command is not told. */
let heldDown = false;
const repeats = Prec.highest(
  EditorView.domEventObservers({
    keydown: (event) => void (heldDown = event.repeat),
    keyup: () => void (heldDown = false),
    blur: () => void (heldDown = false), // the key may come up elsewhere
  }),
);

/** Mod-Enter: the link under or beside the cursor is followed, drawn or not. Never navigates itself, never
 * edits the document. */
function followLinkUnderCursor(v: EditorView): boolean {
  const link = linkAt(v.state, v.state.selection.main.head);
  if (link && heldDown) return true; // one press, one follow
  if (link) followHostForEditor.follow(link.ref);
  return link !== null;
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

/** Whether the note had the focus when it became read-only, which takes it away (`editable: false`). */
let hadFocus = false;

/** Read-only until `thaw` or the buffer is closed. */
function freeze(): void {
  // Not `view.hasFocus`, which is false while the folder dialog holds the window's.
  if (!frozen) hadFocus = view !== null && view.root.activeElement === view.contentDOM;
  frozen = true;
  view?.dispatch({ effects: freezeCompartment.reconfigure(FROZEN_EXTENSIONS) });
}
function thaw(): void {
  frozen = false;
  view?.dispatch({ effects: freezeCompartment.reconfigure([]) });
  // A clock already running keeps its time: restarting it would put the save off.
  if (maxAgeTimer === null) startMaxAge();
  const b = buffer;
  if (!b) return;
  if (held.length > 0 && !draining) void drainHeld(b);
  void register(b);
}

/** Why a vault switch must not start now, or `null` when nothing would be lost: asked before the folder dialog,
 * which a switch that cannot succeed need not show (#151, #390). The flush behind `app://closing` decides. */
async function unsafeToClose(givenUp: () => boolean = () => false): Promise<{ path: string; cause: NotSavedCause } | null> {
  const b = buffer;
  if (!b) return null;
  if (!deleted.value && conflict.value === null && (b.isDirty || b.isSaving)) {
    // A pending autosave is not a reason to refuse: save now, and whatever is typed while that runs (#441),
    // and refuse only if that fails.
    cancelSaveTimers();
    await saveAll(givenUp).catch(() => false);
    // A save refused as stale is explained only once the disk has been asked (#411): the cause is read after
    // that, and what the answer merged is saved as anything unsent is.
    const asked = diffQuestions.get(b);
    if (asked && !givenUp()) {
      let limit: ReturnType<typeof setTimeout> | undefined;
      const late = new Promise<void>((resolve) => (limit = setTimeout(resolve, QUESTION_WAIT_MS)));
      await Promise.race([asked.catch(() => undefined), late]);
      clearTimeout(limit);
      if (!givenUp() && !b.isStale) await saveAll(givenUp).catch(() => false);
    }
    markDirty();
    if (givenUp()) resumeSaveTimers();
  }
  const cause = notSavedCause();
  return cause && buffer ? { path: buffer.path, cause } : null;
}

/** Text that is on no disk yet, or a save still under way: what a reload of the page would lose. */
function hasUnsaved(): boolean {
  return notSavedCause() !== null;
}

/** Saves until nothing is left or a save does not go through; `true` when nothing is left. */
async function saveAll(stop: () => boolean = () => false): Promise<boolean> {
  for (;;) {
    await buffer?.settled();
    if (stop() || !hasUnsaved() || deleted.value || conflict.value !== null) break;
    const outcome = await performSave();
    if (outcome?.kind !== "saved" && outcome?.kind !== "noop") break;
  }
  return !hasUnsaved();
}

/** A reloaded page learnt that another vault is open than it thought: the note it kept is that vault's now. */
function adoptVaultId(id: string): void {
  if (buffer) bufferVaultId = id;
}

/** Set while the open note is shown as plain text because something in the editor failed on it (#398). */
let plainOnly = false;
/** Set while the parser fails on the note: it shows as plain text too, until a parse goes through. */
let parseFailed = false;
/** The text the full layout last failed on: it is not tried twice on the same text. */
let failedOn: Text | null = null;
let layoutTimer: ReturnType<typeof setTimeout> | null = null;
/** Counts the notes shown, so that the host says a plain one once for each. */
let opening = 0;
let toldPlain = "";

function tellPlain(): void {
  if (view && syntaxTreeAvailable(view.state, view.state.doc.length)) parseFailed = syntaxTree(view.state).prop(unparsed) === true;
  const shown = plainOnly || parseFailed;
  const told = `${opening} ${shown}`;
  if (told === toldPlain) return;
  toldPlain = told;
  emit("plain-text", { shown, opening });
}

/** Another note, or none, is in the pane: what was known of the last one is gone. */
function newOpening(): void {
  opening += 1;
  parseFailed = false;
  failedOn = null;
  if (layoutTimer) clearTimeout(layoutTimer);
  layoutTimer = null;
}

/** `plain`: the text and the keys only, nothing that reads the note's structure (#398). */
function buildExtensions(livePreview: boolean, plain = false): Extension[] {
  const parsed = <T extends Extension>(extension: T): Extension => (plain ? [] : extension);
  return [
    freezeCompartment.of(frozen ? FROZEN_EXTENSIONS : []),
    // Read-only until `loadNote` installs a buffer: text typed in any earlier
    // window would have no base to be a patch against (C-04, NFR-REL-01).
    EditorState.readOnly.of(!buffer),
    EditorView.editable.of(!!buffer),
    byteOrderMark,
    parsed(seratMarkdown()),
    // Without the links the completion's own state would be missing, and a timer of it still running would ask for it.
    plain ? autocompletion({ override: [], defaultKeymap: false }) : [],
    parsed(queryHost.of(queryBlocks)),
    embeds && !plain ? embedHost.of(embeds) : [],
    darkCompartment.of(EditorView.darkTheme.of(props.dark)),
    revealCompartment.of(livePreview && !plain ? liveExtensions : []),
    modeCompartment.of(modeClass(livePreview ? "live" : "source")),
    ...typographyExtensions(),
    parsed(linkExtensions({ ipc: props.linkIpc, resolver, getSourcePath: () => buffer?.path ?? null })),
    // Kept in a plain note: it holds the arrival mark, and with no tree there is no link to find.
    ...followExtensions(followHostForEditor),
    repeats,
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
          recordEdit(update.transactions);
        }
        previewSource.value = update.state.doc;
        if (plainOnly) scheduleLayout();
      }
      tellPlain();
    }),
    ...(props.placeholder ? [placeholder(props.placeholder)] : []),
  ];
}

const removeDoubleClickGuard = installDoubleClickGuard();
onBeforeUnmount(removeDoubleClickGuard);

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
      indexRevision.value += 1;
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
      if (status.state.kind === "ready") queries.indexReady();
      // What was answered before the index was ready is asked again once.
      const ready = status.state.kind === "ready";
      if (ready && !indexReady) {
        resolver.invalidate();
        view?.dispatch({ effects: refreshLinks.of(null) });
        indexRevision.value += 1;
      }
      indexReady = ready;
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
  window.addEventListener("focus", onWindowFocus);
  props.ipc
    .onClosingCancelled(onClosingCancelled)
    .then((unlisten) => {
      if (view) unlistenCancelled = unlisten;
      else unlisten();
    })
    .catch(() => {
      /* no event channel (tests, early boot) */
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
    // The one place every change passes (architecture §3.1.1 item 6): read-only stops typing and not a change
    // that code dispatches, and a change filter does not see undo and redo.
    dispatchTransactions: (transactions, target) => {
      const change = frozen ? transactions.findIndex((tr) => tr.docChanged) : -1;
      applyTransactions(change < 0 ? transactions : transactions.slice(0, change), target);
    },
    state: EditorState.create({
      doc: "",
      extensions: buildExtensions(props.livePreview),
    }),
  });
});

onBeforeUnmount(() => {
  unmounted = true;
  cancelRegisterRetry();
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
  unlistenCancelled?.();
  unlistenCancelled = null;
  window.removeEventListener("focus", onWindowFocus);
  cancelSaveTimers();
  void performSave();
  unlistenFonts?.();
  unlistenFonts = null;
  if (layoutTimer) clearTimeout(layoutTimer);
  view?.destroy();
  view = null;
});

watch(
  () => props.livePreview,
  (enabled) => {
    view?.dispatch({
      effects: [
        revealCompartment.reconfigure(enabled && !plainOnly ? liveExtensions : []),
        modeCompartment.reconfigure(modeClass(enabled ? "live" : "source")),
      ],
    });
    if (enabled) tryLayout();
  },
);

watch(
  () => props.dark,
  (dark) => view?.dispatch({ effects: darkCompartment.reconfigure(EditorView.darkTheme.of(dark)) }),
);

/** Puts a change made in the editor into the buffer, to be saved. */
function recordEdit(transactions: readonly Transaction[]): void {
  buffer?.recordChange(transactions.map((tr) => tr.changes).reduce((acc, cs) => acc.compose(cs)));
  markDirty();
  scheduleAutosave();
}

/** Latest `loadNote` call; a load superseded while it awaited the flush must
 * not install its (now stale) text. */
let loadToken = 0;

/** A state of the whole editor; `history`: the undo history of the state it takes the place of. */
function stateFor(doc: string | Text, selection: EditorSelection | { anchor: number }, plain: boolean, history?: unknown): EditorState {
  const extensions = buildExtensions(props.livePreview, plain);
  if (history !== undefined) extensions.push(historyField.init(() => history));
  return EditorState.create({ doc, selection, extensions });
}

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
  const at = { anchor: startOfText(text) };
  newOpening();
  suppressChangeTracking = true;
  try {
    view.setState(stateFor(text, at, false));
    plainOnly = false; // set once the state is in: a `setState` that throws leaves the one there was
  } catch (error) {
    // The buffer is already this note's: left as it was, the screen would still show the one before, and the
    // keys typed there would be written into this one (#398; NFR-REL-01). Show this note, as plain text.
    console.warn("The editor could not lay out this note; it is shown as plain text.", error);
    view.setState(stateFor(text, at, true));
    plainOnly = true;
    failedOn = view.state.doc;
  } finally {
    suppressChangeTracking = false;
  }
  previewSource.value = view.state.doc;
  previewPlace.value = { subpath: null }; // another note: its top
  tellPlain();
}

/** Where the caret's line is on screen, or else the top line: the returned function puts it back there. */
function keepPlace(target: EditorView): () => void {
  const top = target.scrollDOM.scrollTop;
  const head = target.state.selection.main.head;
  const caret = target.lineBlockAt(head).top - top;
  const anchor = caret >= 0 && caret < target.scrollDOM.clientHeight ? head : target.lineBlockAtHeight(top).from;
  const below = Math.max(0, target.lineBlockAt(anchor).top - top);
  return () => target.dispatch({ effects: EditorView.scrollIntoView(anchor, { y: "start", yMargin: below }) });
}

/** The note of `from` as plain text, with its selection and undo history. */
function showPlain(target: EditorView, from: EditorState): void {
  target.setState(stateFor(from.doc, from.selection, true, from.field(historyField, false)));
  plainOnly = true;
  failedOn = from.doc;
  previewSource.value = target.state.doc;
  tellPlain();
}

/** Tries the full layout again after a pause in typing, never on a key press (NFR-PRF-02). */
function scheduleLayout(): void {
  if (layoutTimer) clearTimeout(layoutTimer);
  layoutTimer = setTimeout(tryLayout, AUTOSAVE_IDLE_MS);
}

function tryLayout(): void {
  layoutTimer = null;
  if (!view || !plainOnly || (failedOn && view.state.doc.eq(failedOn))) return;
  if (view.composing) return scheduleLayout();
  const plain = view.state;
  const putBack = keepPlace(view);
  try {
    view.setState(stateFor(plain.doc, plain.selection, false, plain.field(historyField, false)));
    plainOnly = false;
  } catch (error) {
    console.warn("The editor still cannot lay out this note.", error);
    showPlain(view, plain);
  }
  putBack();
  tellPlain();
}

/**
 * Applies `transactions`, and keeps what was typed when that throws (#398; NFR-REL-01, FR-EDT-01). Thrown while
 * the view draws, the state has changed and the update listeners have not run: the change is recorded here.
 * Thrown while the new state is computed, nothing was taken: the changes and the selections are made again in a
 * plain state, else the next key would go in at the old place. Either way the note goes on as plain text, with its
 * undo history. The error goes on if there is nothing to keep or
 * nothing to fall back to: a transaction made for another text (CodeMirror refuses it), or a plain state that
 * throws too.
 */
function applyTransactions(transactions: readonly Transaction[], target: EditorView): void {
  const before = target.state;
  try {
    target.update(transactions);
  } catch (error) {
    const taken = target.state !== before;
    const changes = transactions.filter((tr) => tr.docChanged);
    // What the person did and has to see done: a change, or where the caret was put.
    const kept = transactions.filter((tr) => tr.docChanged || tr.selection);
    if (!taken && (kept.length === 0 || transactions[0]!.startState !== before || plainOnly)) throw error;
    console.warn("The editor could not show a change; the note is shown as plain text.", error);
    if (taken) {
      if (!suppressChangeTracking && changes.length > 0) recordEdit(transactions);
      showPlain(target, target.state);
      return;
    }
    showPlain(target, before);
    for (const tr of kept) {
      // An undo or a redo is asked of the history again: made as a new edit it would leave nothing to redo.
      if (tr.isUserEvent("undo")) undo(target);
      else if (tr.isUserEvent("redo")) redo(target);
      else replay(tr, target);
    }
    failedOn = target.state.doc;
  }
}

function replay(tr: Transaction, target: EditorView): void {
  const event = tr.annotation(Transaction.userEvent);
  target.dispatch({
    changes: tr.changes,
    selection: tr.newSelection,
    scrollIntoView: tr.scrollIntoView,
    annotations: [
      Transaction.addToHistory.of(tr.annotation(Transaction.addToHistory) ?? true),
      fromDisk.of(tr.annotation(fromDisk) ?? false),
      ...(event === undefined ? [] : [Transaction.userEvent.of(event)]),
    ],
  });
}

/**
 * Starts editing `path` (content `text`, on-disk hash `baseHash`) — used once
 * per note, when it is opened. Any previous note's edits are flushed to disk
 * first (awaiting an in-flight save too) and the buffer is replaced only once
 * they are safe. Resolves `false`, leaving the previous note untouched, if
 * they could not be saved (stale or refused) or a newer `loadNote` superseded
 * this one: the caller must reconcile (ADR-0016 §4) rather than lose edits.
 */
async function loadNote(
  text: string,
  path: string,
  baseHash: string,
  /** Asked when the note held is saved and another is about to take its place: `false` keeps it (#441). */
  proceed: () => boolean = () => true,
): Promise<boolean> {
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
      // A load given up or superseded starts no further save: the timers, or the newer load, see to the rest.
      clean = await old.flush(props.ipc, () => token !== loadToken);
      // A save that went through: the file is there, however this load ends. A recreation's write is not
      // one of these: it lifts the deletion itself, unless the note was reported gone while it ran.
      if (old === buffer && old.baseHash !== before && deletions === reported) liftDeletion();
      markDirty();
      dropFalseConflict(old);
      // Given up (*Stay on this note*) before the refusal came: a file that changed is still said.
      if (token !== loadToken && old === buffer && old.isStale && !frozen) void requestFreshDiff(old);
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
    if (moved && path === old.path) {
      // The same note was saved meanwhile: `text` was read before that, so the buffer is the newer of the two and
      // stays, with its undo history (#392). What any load clears is cleared.
      conflict.value = null;
      // A deletion reported during this load's own flush is newer than what was written: it stays, with its notice.
      if (deletions === reported) {
        deleted.value = false;
        flash.value = null;
      }
      comparing.value = null;
      blocked.value = false;
      markDirty();
      void register(old);
      return true;
    }
    if (!proceed()) return false;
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
  flash.value = null;
  comparing.value = null;
  blocked.value = false;
  replaceState(text);
  markDirty();
  void register(next);
  return true;
}

/** Ends a `loadNote` that waits for a save, without loading anything else (#441). The save goes on, the note
 * stays, and its save timers, which the load had stopped, start again. */
function giveUpLoad(): void {
  ++loadToken;
  resumeSaveTimers();
}

function resumeSaveTimers(): void {
  if (buffer?.isDirty && !deleted.value && conflict.value === null) scheduleAutosave();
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
  flash.value = null;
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

/**
 * Inserts `text` at the cursor (file-tree "insert link"). An ordinary edit:
 * it enters the undo stack and the buffer like typing. False when no note is
 * open (the editor is read-only), so the caller can say why it did nothing.
 */
function insertAtCursor(text: string): boolean {
  if (!view || !buffer) return false;
  if (frozen) return true; // nothing changes the note during a switch, and there is nothing to say of it
  view.dispatch({ ...view.state.replaceSelection(text), scrollIntoView: true, userEvent: "input" });
  view.focus();
  return true;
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

/** The place a followed link names (lines of `[from, to]`) is marked for a moment, and the split preview shows
 * it too. */
function arrive(from: number, to: number, subpath: string): void {
  view?.dispatch({ effects: setArrival.of({ from, to }) });
  previewPlace.value = { subpath };
}

async function triggerSave(): Promise<SaveOutcome | null> {
  return performSave(true);
}

const isDirty = computed(() => dirty.value);

defineExpose({
  setText,
  getText,
  focus,
  insertAtCursor,
  revealOffset,
  arrive,
  loadNote,
  /** The disk version the buffer is a patch against: not the one `loadNote` was given if it kept the buffer. */
  baseHash: () => buffer?.baseHash ?? null,
  closeNote,
  unsafeToClose,
  giveUpLoad,
  resumeSaveTimers,
  switchRefusal,
  hasUnsaved,
  saveAll,
  adoptVaultId,
  holdsNote: () => buffer !== null,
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
      class="serat-external-notice serat-external-conflict"
      role="status"
      tabindex="0"
      :inert="underCompare"
      data-testid="external-conflict"
      @keydown.esc.stop.prevent="minimised = true"
    >
      <div class="serat-external-row">
        <span>This note changed on disk and your unsaved edits overlap the change. Nothing has been discarded.</span>
        <button type="button" data-testid="keep-mine" @click="keepMine()">Keep mine</button>
        <button type="button" data-testid="take-theirs" @click="takeTheirs()">Take theirs</button>
        <button type="button" data-testid="compare" @click="compareExternal">Compare</button>
      </div>
      <!-- Its own live region, in the card before it has words, so that the sentence is read alone (#456). -->
      <div class="serat-external-failed" role="status" data-testid="external-read-failed">{{ readFailed ? READ_FAILED : "" }}</div>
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
      :held="heldNewer"
      :report="compareReport"
      @close="comparing = null"
      @show-newer="showNewer"
      @keep-mine="resolveFromCompare(keepMine)"
      @take-theirs="resolveFromCompare(takeTheirs)"
    />
    <Preview
      v-if="!livePreview"
      class="serat-editor-split-preview"
      :inert="underCompare"
      :source="previewSource"
      :embeds="previewEmbeds"
      :revision="indexRevision"
      :place="previewPlace"
      :links="followHostForEditor"
      @wikilink-click="(t) => followHostForEditor.follow({ kind: 'wiki', target: t, isEmbed: false })"
      @external-link-click="(u) => followHostForEditor.follow({ kind: 'url', address: u })"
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
.serat-external-conflict {
  flex-direction: column;
  align-items: stretch;
  gap: 0;
}
.serat-external-row {
  display: flex;
  gap: 0.5em;
  align-items: center;
}
/* It adds nothing to the card's width, so that no button moves when the words come or go. */
.serat-external-failed {
  width: 0;
  min-width: 100%;
  color: var(--serat-text-primary);
}
.serat-external-failed:not(:empty) {
  margin-top: 4px;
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
