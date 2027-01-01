<!--
  Task #98 (P0) mounted a plain text box; task #21 (P1: FR-EDT-01/02/03/10,
  NFR-PRF-02, ADR-0006, ADR-0016) puts the hybrid live-preview editor behind
  it. No file tree/lens switcher/wikilink UI yet — those are their own
  tasks (#1-#4, #22) — this file's job is still just "one buffer", but that
  buffer now saves through `save_patch` patch sets (ADR-0016 §2) instead of
  whole-document `write_file`, debounced/blurred/closed internally by
  `CodeMirrorEditor.vue` rather than driven from here.
-->
<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, provide, reactive, ref, watch, type Ref } from "vue";

import { usePaneFlyovers, type PaneId } from "@/layout/usePaneFlyovers";
import IndexUnavailable from "@/index/IndexUnavailable.vue";
import SearchBehind from "@/index/SearchBehind.vue";
import BacklinksPane from "@/panes/BacklinksPane.vue";
import SearchPanel from "@/panes/SearchPanel.vue";
import { locateBlock } from "@/panes/locate";
import { textFromString } from "@/editor/patches";
import type { FileContents } from "@/ipc/generated/FileContents";
import FileTree from "@/tree/FileTree.vue";
import ViewerHost from "@/viewers/ViewerHost.vue";
import { isViewerPath } from "@/viewers/assetKind";
import { readFile } from "@/ipc/client";
import type { BlockLocation } from "@/ipc/generated/BlockLocation";

/** The switcher's heading target, kept across a download. */
type SwitcherHeading = { text: string; byteStart: number } | null;

import type { UnlistenFn } from "@tauri-apps/api/event";

import type { SaveOutcome } from "@/editor/buffer";
import CodeMirrorEditor, { type FollowLinkTarget } from "@/editor/CodeMirrorEditor.vue";
import type { VaultOpened } from "@/ipc/generated/VaultOpened";
import { chooseVault, createFolder, indexStatus, isIpcError, onExternalChange, onIndexStatus, onVaultOpened, writeFile } from "@/ipc/client";
import { installNativeMenuPolicy } from "@/nativeMenu";
import { describeCreateError, noteFileName, type CreateRequest } from "@/tree/createEntry";
import { childPath } from "@/tree/treeModel";
import { hydrateBuffer, schedulePaintMark } from "@/startup";
import TypeWarningBar from "@/warnings/TypeWarningBar.vue";
import { describeIndexCheckDetail, INDEX_CHECK_TEXT, useVaultStore } from "@/stores/vault";
import { NEXT_THEME, THEME_LABELS, useThemeStore } from "@/stores/theme";
import { CommandRegistry, COMMANDS_KEY, type Command } from "@/editor/commands";
import RefusedNames from "@/refused/RefusedNames.vue";
import { notCounted } from "@/refused/unreadText";
import { escapeUntrusted } from "@/refused/refusedText";
import PlainTextNote from "@/save/PlainTextNote.vue";
import SaveFailureNotice from "@/save/SaveFailureNotice.vue";
import {
  REFUSED_GUIDANCE,
  refusedLine,
  SWITCH_SAVED_LATE,
  SWITCH_WAITING,
  SWITCH_WAITING_AFTER_MS,
  noteSavedNow,
  noteSaving,
  noteWaitLine,
  noteWaitWords,
  STAY_IN_VAULT,
  STAY_ON_NOTE,
  VAULT_WAIT_WORDS,
  vaultSavedNow,
  vaultWaitLine,
  WAIT_LINE_AFTER_MS,
  type NotSavedCause,
} from "@/save/switchRefusalText";
import { lostLine, NOT_SAVED_SAID, saveErrorReason, saveSystemMessage } from "@/save/saveFailureText";
import { defaultEditorIpc, type EditorIpcAdapter } from "@/ipc/editorAdapter";
import SettingsNotice from "@/settings/SettingsNotice.vue";
import NotLocalFiles from "@/hydrate/NotLocalFiles.vue";
import OnlineOnlyPane from "@/hydrate/OnlineOnlyPane.vue";
import { useHydrationStore } from "@/stores/hydration";
import type { AssetHit } from "@/panes/hitPlace";
import { onHydrating } from "@/ipc/client";
import ExtractionNotice from "@/extraction/ExtractionNotice.vue";
import { registerTreeInsertLink, TREE_INSERT_LINK_ID } from "@/tree/insertLinkCommand";
import { detectPlatform } from "@/editor/codemirrorSetup";
import { blockOffsetsById, headingDocOffset, headingOffsetByName } from "@/overlays/headingTarget";
import CommandPalette from "@/overlays/CommandPalette.vue";
import { COVER_INSERT_LINE, COVER_REASON, coveredReason, type NoteCover } from "@/overlays/noteCover";
import QuickSwitcher from "@/overlays/QuickSwitcher.vue";
import { getUiSettings, openUrl, setLivePreview } from "@/ipc/client";
import { focusedLine, readAddress } from "@/editor/address";
import { parseLinkInner } from "@/editor/linkState";

const store = useVaultStore();
const theme = useThemeStore();
/** What loading the settings file replaced; known at boot (BootInfo). */
const settingsProblems = window.__SERAT_BOOT__?.settings_problems ?? [];
const indexDescription = computed(() => store.indexStatusDetail ?? store.indexRebuildDetail ?? store.indexStatusText);
const indexTitle = computed(() => [indexDescription.value, store.paintLine, store.usableLine].filter(Boolean).join("\n"));
const hydration = useHydrationStore();
const onlineOnlyRef = ref<InstanceType<typeof OnlineOnlyPane> | null>(null);
const viewerRef = ref<InstanceType<typeof ViewerHost> | null>(null);
const warningsRef = ref<InstanceType<typeof TypeWarningBar> | null>(null);
/** How long the warning bar waits for the paint mark at most. */
const PAINT_WAIT_MS = 10_000;
/** Settles with the first paint mark: the warning bar asks nothing before it (NFR-PRF-01). */
let releaseAfterPaint: () => void;
const firstPaintMarked = new Promise<void>((resolve) => (releaseAfterPaint = resolve));
/** Unmounted: a listener that resolves late is released at once. */
let disposed = false;
const notLocalRef = ref<InstanceType<typeof NotLocalFiles> | null>(null);
let unlistenHydrating: UnlistenFn | null = null;
/** Bumped by every open: a finished download of a superseded one opens nothing. */
let openSeq = 0;
/** For the editor: a link's answer that comes after another open is dropped. */
const openGeneration = (): number => openSeq;
/** Where the file being downloaded was to be opened (backlink, search hit, switcher heading). */
let pendingTarget: {
  block: BlockLocation | null;
  heading: SwitcherHeading;
  asset: AssetHit | null;
  /** Set by a followed link, after `openNote` has set the rest. */
  link?: { subpath: string | null };
} = {
  block: null,
  heading: null,
  asset: null,
};
/** Downloaded for the current open: still not local after that offers Download, it never loops. */
let downloaded: string | null = null;
/** A `loadNote` in flight: which note the editor holds is not settled until it ends. */
let loading: Promise<unknown> | null = null;
/** The open note was reported removed since it was loaded: once it reads again, a clean buffer is reloaded. */
let removedNote: string | null = null;
/** The note `loadNote` is installing, and whether it was reported removed meanwhile. */
let incoming: { path: string; removed: boolean } | null = null;
/** Bumped when the buffer goes from clean to edited, and by every external change reported for the open
 * note: a reopen's read that either happened during is not installed. */
let bufferTouched = 0;
const NOT_OPENED = "not opened: the current note has changes that could not be saved yet";
// The "not saved" lines have their own place on the strip, so no other message can take one down
// (editor.md, "Saving and the status strip"). Each holds until the open note's text is safe.
/** What the last failed save said, and what the system said of it (the panel's alone). */
const saveFailure = ref<{ text: string; system: string | null; changedOnDisk?: boolean } | null>(null);
/** The "back, but not saved" line: a note that came back and could not take the unsaved text. */
const keptMark = ref<string | null>(null);
/** Another note was asked for and this one could not be saved first. */
const notOpened = ref(false);
/** Said once per failure episode, to screen readers only: empty between episodes. */
const saveFailureSaid = ref("");
/** Notes of a closed vault whose last changes were never written. Nothing done in the open one clears these. */
const lostSaves = ref<string[]>([]);
const lostSaveSaid = ref("");
/** The open note's lines on the strip, in the spec's order. */
const failureLines = computed(() =>
  // While `Not saved — file changed on disk` stands, it says the same and has the action (editor.md, "The not-saved line").
  [saveBlocked.value && saveFailure.value?.changedOnDisk ? null : (saveFailure.value?.text ?? null), keptMark.value, notOpened.value ? NOT_OPENED : null].filter((line) => line !== null),
);

/** A refused vault switch (editor.md): its line in the not-saved item, with what to do. */
const switchRefused = ref<{ line: string; guidance: string; seq: number; focus: boolean } | null>(null);
/** What the strip says of a switch: that it waits on a save, or that the save finished too late. */
const switchSaid = ref("");
let switchRefusals = 0;
let switchWaitTimer: ReturnType<typeof setTimeout> | null = null;

function endSwitchWait(): void {
  if (switchWaitTimer) clearTimeout(switchWaitTimer);
  switchWaitTimer = null;
  if (switchSaid.value === SWITCH_WAITING) switchSaid.value = "";
}

function showSwitchRefusal(refusal: { path: string; cause: NotSavedCause } | null, focus = true): void {
  endSwitchWait();
  if (refusal === null) {
    switchRefused.value = null;
    switchSaid.value = SWITCH_SAVED_LATE;
    return;
  }
  switchRefusals += 1;
  switchRefused.value = {
    line: refusedLine(escapeUntrusted(refusal.path)),
    guidance: REFUSED_GUIDANCE[refusal.cause],
    seq: switchRefusals,
    focus,
  };
  if (!focus) void say(switchRefused.value.line);
}

// --- A save that is waited for (#441; editor.md, "A switch that waits for a save") -----------------

/** The one wait there is: for a vault switch (`next` null) or for another note. */
interface SaveWait {
  current: string;
  next: string | null;
  /** The strip message is up (500 ms), and later the line (2 s). */
  saying: boolean;
  lineUp: boolean;
  /** Nothing typed, pressed or run since the command: what may take focus, and what may act by itself. */
  untouched: boolean;
  /** The open keeps focus in the tree: the panel never takes it. */
  keepFocus: boolean;
  timers: Array<ReturnType<typeof setTimeout>>;
}
let wait: SaveWait | null = null;
const waitShown = ref<{ line: string; words: string[]; button: string; seq: number; focus: boolean } | null>(null);
/** A line that is not focused is spoken once. */
const lineSaid = ref("");

async function say(text: string): Promise<void> {
  lineSaid.value = "";
  await nextTick();
  lineSaid.value = text;
}

function waitMessage(w: SaveWait): string {
  return w.next === null ? SWITCH_WAITING : noteSaving(escapeUntrusted(w.current), escapeUntrusted(w.next));
}

function showWaitLine(focus: boolean): void {
  const w = wait;
  if (!w) return;
  w.saying = w.lineUp = true;
  switchSaid.value = "";
  switchRefused.value = null;
  const current = escapeUntrusted(w.current);
  const next = w.next === null ? null : escapeUntrusted(w.next);
  switchRefusals += 1;
  waitShown.value = {
    line: next === null ? vaultWaitLine(current) : noteWaitLine(current, next),
    words: next === null ? VAULT_WAIT_WORDS : noteWaitWords(current),
    button: next === null ? STAY_IN_VAULT : STAY_ON_NOTE,
    seq: switchRefusals,
    focus,
  };
  if (!focus) void say(waitShown.value.line);
}

/** Anything typed or pressed outside the line and its panel. */
function onTouch(event: Event): void {
  if (!wait) return;
  if (event instanceof KeyboardEvent && ["Shift", "Control", "Alt", "Meta"].includes(event.key)) return;
  if (event.composedPath().some((at) => at instanceof Element && at.classList.contains("save-failure-item"))) return;
  wait.untouched = false;
}
const TOUCHES = ["keydown", "pointerdown", "beforeinput", "paste", "drop"] as const;

function startWait(current: string, next: string | null, keepFocus = false): void {
  endWait();
  const w: SaveWait = { current, next, saying: false, lineUp: false, untouched: true, keepFocus, timers: [] };
  wait = w;
  switchSaid.value = "";
  w.timers = [
    setTimeout(() => {
      w.saying = true;
      switchSaid.value = waitMessage(w);
    }, SWITCH_WAITING_AFTER_MS),
    setTimeout(() => showWaitLine(w.untouched && !w.keepFocus), WAIT_LINE_AFTER_MS),
  ];
  for (const name of TOUCHES) window.addEventListener(name, onTouch, true);
}

function endWait(): void {
  if (!wait) return;
  for (const timer of wait.timers) clearTimeout(timer);
  if (wait.saying) switchSaid.value = "";
  wait = null;
  waitShown.value = null;
  lineSaid.value = "";
  for (const name of TOUCHES) window.removeEventListener(name, onTouch, true);
}

/** Ends the wait for another note; a vault switch goes on waiting for its save. */
function endNoteWait(): void {
  if (wait && wait.next !== null) endWait();
}

/** Whatever was chosen and is not yet shown is not shown: its read or load installs nothing. */
function dropPendingOpen(): void {
  ++openSeq;
  editorRef.value?.giveUpLoad();
  loading = null;
  refusedOpens += 1; // nothing was opened: a pane that was to close stays
}

/** The note chosen is given up: the one in the editor stays, and its save goes on. */
function giveUpNote(): void {
  dropPendingOpen();
  endWait();
}

/** Choices that `Open vault…` gave up: what was to follow one of them (taking the focus) is not done. */
let droppedChoices = 0;

/** `Open vault…` has a save to wait for: a note chosen before it and not yet shown is given up (editor.md). */
function giveUpPendingNote(): void {
  droppedChoices += 1;
  const pane = hydration.pane;
  if (pane?.phase === "downloading" && pendingTarget.asset === null && !isViewerPath(pane.path)) hydration.close();
  dropPendingOpen();
}

/** Counts the attempts at a switch: an answer to one that was given up opens nothing. */
let switchAttempt = 0;

function giveUpSwitch(): void {
  switchAttempt += 1;
  openingVault = false;
  editorRef.value?.resumeSaveTimers();
  endWait();
}

/** *Stay in this vault*, *Stay on this note*. */
function onStay(): void {
  if (!wait) return;
  if (wait.next === null) giveUpSwitch();
  else giveUpNote();
  focusWhatIsOpen();
}

/** From `app://closing` until the switch is refused or the new vault is adopted: the window may then be closing
 * over text that cannot be saved, and is not to be stopped by a second question. */
let closingAsked = false;

function onClosingStarted(): void {
  closingAsked = true;
  if (!openingVault) return; // the window is closing
  endSwitchWait();
  switchWaitTimer = setTimeout(() => (switchSaid.value = SWITCH_WAITING), SWITCH_WAITING_AFTER_MS);
}

function onClosingCancelled(): void {
  closingAsked = false;
  endSwitchWait();
}

/** The line goes when the note's text is safe. */
function onUnsafeChanged(unsafe: boolean): void {
  if (!unsafe) switchRefused.value = null;
}

/** A reload destroys the page and its buffer with no close handshake: unsaved text makes the web view ask
 * first, and is saved meanwhile (architecture §3.4, "After a page reload"). */
function onBeforeUnload(event: BeforeUnloadEvent): void {
  if (closingAsked || !editorRef.value?.hasUnsaved()) return;
  event.preventDefault();
  event.returnValue = "";
  void editorRef.value.saveAll();
}

/** Serat has no use for the web view's reload keys. */
function onReloadKeys(event: KeyboardEvent): void {
  if (event.key === "F5" || (event.ctrlKey && !event.altKey && event.key.toLowerCase() === "r")) event.preventDefault();
}

function clearSaveFailure(): void {
  saveFailure.value = null;
  keptMark.value = null;
  notOpened.value = false;
  saveFailureSaid.value = "";
}

function onSaveLost(path: string): void {
  const name = escapeUntrusted(path);
  // One line per path: the same path lost from two vaults shares it, and is spoken both times.
  if (!lostSaves.value.includes(name)) lostSaves.value.push(name);
  const line = lostLine(name);
  if (lostSaveSaid.value !== line) lostSaveSaid.value = line;
  else {
    // The same note lost again: emptied first, so that it is spoken again.
    lostSaveSaid.value = "";
    void nextTick(() => (lostSaveSaid.value = line));
  }
}

/** The editor, or what stands in its place, takes the focus; with no note open the workspace does. */
function focusWhatIsOpen(): void {
  focusDocument();
  keepFocusOffBody();
}

function dismissLostSaves(): void {
  lostSaves.value = [];
  lostSaveSaid.value = "";
}
/** The editor's backend. A difference the editor asks for is applied to the buffer with no event of its
 * own, and may be the only word that the note was removed. */
const editorIpc: EditorIpcAdapter = {
  ...defaultEditorIpc,
  requestExternalDiff: async (args) => {
    const answer = await defaultEditorIpc.requestExternalDiff(args);
    if (answer && args.path === store.openNote) {
      bufferTouched += 1;
      if (answer.kind === "deleted") removedNote = args.path;
    }
    return answer;
  },
};
const editorRef = ref<InstanceType<typeof CodeMirrorEditor> | null>(null);
let unlistenIndexStatus: UnlistenFn | null = null;
let unlistenVaultOpened: UnlistenFn | null = null;
let unlistenExternalChange: UnlistenFn | null = null;
const searchOpen = ref(false);
/** The PDF/image open in place of the editor (binary-viewers.md); null = the editor shows. */
const viewing = ref<string | null>(null);
/** The search hit the viewer was last opened at: a new object per open, so the same hit lands again. */
const viewerHit = ref<AssetHit | null>(null);
const editorDirty = ref(false);
/** "Updated externally" in the status strip for 3 s after a disjoint external edit was merged
 * into unsaved work (external-change-notice.md, outcome table). */
const updatedExternally = ref(false);
let updatedTimer: ReturnType<typeof setTimeout> | null = null;
/** The persistent "Not saved - file changed on disk" line (editor.md, StaleHash sequencing). */
const saveBlocked = ref(false);
watch(saveBlocked, async (blocked) => {
  // No notice on the note announces this case: said once per failure episode.
  if (blocked) return void (saveFailureSaid.value = NOT_SAVED_SAID);
  // The line goes with its button: focus that was on it returns to what is open.
  if (!document.activeElement?.closest('[data-testid="blocked-compare"]')) return;
  await nextTick();
  focusWhatIsOpen();
});

function onExternalMerged(): void {
  updatedExternally.value = true;
  if (updatedTimer) clearTimeout(updatedTimer);
  updatedTimer = setTimeout(() => {
    updatedTimer = null;
    updatedExternally.value = false;
  }, 3000);
}

const refusedRef = ref<InstanceType<typeof RefusedNames> | null>(null);
const treeRef = ref<InstanceType<typeof FileTree> | null>(null);
const backlinksRef = ref<InstanceType<typeof BacklinksPane> | null>(null);
const searchRef = ref<InstanceType<typeof SearchPanel> | null>(null);
/** Below 720 px the tree is a flyover (file-tree.md, Responsive); this is its open state. */
/* The collapsed panes (#412). Opening one moves focus into it; Esc, or its title bar button, closes it and
   leaves focus on that button; focus or a press in the editor column closes it and takes nothing. */
const treePane = ref<HTMLElement | null>(null);
const contextPane = ref<HTMLElement | null>(null);
const paneRefs: Record<PaneId, Ref<HTMLElement | null>> = { tree: treePane, context: contextPane };
/* Docked panes the user has closed (#418; components.md, "Three-pane layout"). Kept for this run only. Below its
   breakpoint a pane is a flyover and this is not looked at. */
const shut = reactive<Record<PaneId, boolean>>({ tree: false, context: false });
const { flyover, collapsed, show, hide, keepFocused } = usePaneFlyovers(
  (id) => paneRefs[id].value,
  (id) => (shut[id] = false),
);

/** Brings a pane into view for what is about to use it: docked again, or its flyover up in a small window. */
function reveal(id: PaneId): void {
  if (collapsed(id)) show(id);
  else shut[id] = false;
}

/** ⌘B and ⌘. : the docked pane, or in a small window its flyover. Focus inside a pane that goes, goes to what is
 * open (as for any focus that cannot stay, #419). */
function togglePane(id: PaneId): void {
  // Not under an overlay (the switcher, the palette, the tree's menu): what it would hide may be where it returns.
  if (switcherOpen.value || paletteOpen.value || document.activeElement?.closest('[role="menu"]')) return;
  const small = collapsed(id);
  if (small ? flyover.value !== id : shut[id]) return small ? toggleFlyover(id) : void (shut[id] = false);
  const held = paneRefs[id].value?.contains(document.activeElement);
  if (small) hide(id);
  else shut[id] = true;
  if (!held) return;
  // Let go first: the engine drops focus from a hidden element only later, and with no note open nothing takes
  // it at once, so the look for <body> would still see it there.
  (document.activeElement as HTMLElement).blur();
  focusWhatIsOpen();
}
const treeToggle = ref<HTMLButtonElement | null>(null);
const contextToggle = ref<HTMLButtonElement | null>(null);

function focusPane(id: PaneId): void {
  if (id === "tree") treeRef.value?.focusTree();
  else if (searchOpen.value) searchRef.value?.focus();
  else backlinksRef.value?.focus();
}

function toggleFlyover(id: PaneId): void {
  if (flyover.value === id) return closeFlyover(id);
  if (id === "context") {
    if (!closedByHit) searchBrought = false;
    closedByHit = false;
  }
  show(id);
  void nextTick(() => focusPane(id)); // hidden until the class is on
}

/** A title bar button: below its pane's breakpoint it works the flyover. While the docked pane is closed it docks
 * it and moves focus into it, and the button goes (#418; components.md, "Three-pane layout"). */
function onPaneButton(id: PaneId): void {
  if (collapsed(id)) return toggleFlyover(id);
  shut[id] = false;
  void nextTick(() => {
    focusPane(id);
    keepFocusOffBody();
  });
}

/** The search command itself brought the context flyover up: then one Esc closes both (components.md, "Side
 * panes in a small window"). */
let searchBrought = false;
/** A hit opened from the context pane closed its flyover: the button then shows the same search again. */
let closedByHit = false;

/** A title bar button the growing window has hidden while it had focus: the focus goes to what is open. */
function onToggleFocusout(id: PaneId, event: FocusEvent): void {
  if (event.relatedTarget || collapsed(id) || shut[id]) return; // the button is still there
  void nextTick(() => {
    focusDocument();
    keepFocusOffBody();
  });
}

function closeFlyover(id: PaneId): void {
  hide(id);
  (id === "tree" ? treeToggle : contextToggle).value?.focus();
}

/** Esc nothing inside the pane took for itself (the tree filter, the search panel). */
function onFlyoverKeydown(id: PaneId, event: KeyboardEvent): void {
  if (event.key !== "Escape" || event.defaultPrevented || flyover.value !== id) return;
  event.preventDefault();
  closeFlyover(id);
}
/** A selected folder whose listing has not arrived yet: the context pane says "Listing…". */
const pendingListing = ref<string | null>(null);
/** Set when the tree reports the open note was deleted (backlinks-pane.md: "This note no longer exists"). */
const missingNote = ref<string | null>(null);
const openNoteMissing = computed(() => missingNote.value !== null && missingNote.value === store.openNote);
let focusBeforeSearch: HTMLElement | null = null;

function onTreeRemoved(path: string): void {
  const open = store.openNote;
  if (open !== null && (open === path || open.startsWith(`${path}/`))) missingNote.value = removedNote = open;
  if (incoming && (incoming.path === path || incoming.path.startsWith(`${path}/`))) incoming.removed = true;
}

/** Delete-then-create saves and git checkouts remove and re-add a path: the note exists again. */
function onTreeAdded(path: string): void {
  const gone = missingNote.value;
  if (gone !== null && (gone === path || gone.startsWith(`${path}/`))) missingNote.value = null;
}

/**
 * The tree's open event. `newTab` is ignored: there are no tabs in P1. On a narrow
 * window the flyover closes after a selection and focus returns to the editor.
 */
async function onTreeOpen(payload: { path: string; newTab: boolean; keepFocus: boolean }): Promise<void> {
  const refusals = refusedOpens;
  await openNote(payload.path, null, null, null, payload.keepFocus);
  if (refusals !== refusedOpens) return; // the open note cannot be saved: nothing was opened, the pane stays
  if (flyover.value === "tree" && !payload.keepFocus) {
    hide("tree");
    await nextTick();
    focusDocument();
  }
}

/**
 * F2. Rename and move are P3 (FR-VLT-09: they need link repair) and contracts/ipc.rs has no command
 * for them, so say so rather than do nothing.
 */
function onTreeRename(_payload: { path: string }): void {
  store.setMark("Rename arrives with link repair (P3): renaming without repairing links would break them.");
}

/**
 * New note / New folder (FR-VLT-11, US-41). A note is `write_file` with `base_hash: null` (ADR-0016), empty
 * and without a template; a folder is `create_folder`. Resolves to `null`, or to the core's refusal as a
 * sentence (the tree keeps its prompt open and shows it). The tree itself changes only when the watcher's
 * `Upsert` arrives: nothing is inserted optimistically.
 */
async function createEntry(request: CreateRequest): Promise<string | null> {
  const fileName = request.kind === "note" ? noteFileName(request.name) : request.name.trim();
  if (fileName === null || fileName === "") return "Give it a name.";
  const path = childPath(request.dir, fileName);
  try {
    if (request.kind === "note") {
      await writeFile({ path, text: "", base_hash: null });
    } else {
      const made = await createFolder({ path });
      if (!made.created) return `A folder named \u201C${fileName}\u201D already exists here.`;
    }
  } catch (error) {
    return describeCreateError(error, request.kind, fileName);
  }
  if (request.kind === "note") {
    onTreeAdded(path); // it exists now, whether or not the watcher has said so
    // The new note opens in the editor and takes focus (US-41).
    hide("tree");
    if ((await openNote(path)) !== null) {
      await nextTick();
      focusDocument();
    }
  }
  return null;
}

/** The switcher's `Create note "xyz"` row: in the tree's current folder, or at the path typed when it has a `/`. */
function createNoteFromSwitcher(typed: string): Promise<string | null> {
  const dir = typed.includes("/") ? "" : (treeRef.value?.currentDir() ?? "");
  return createEntry({ kind: "note", dir, name: typed });
}

function startCreate(kind: "note" | "folder"): void {
  reveal("tree");
  switcherOpen.value = false;
  paletteOpen.value = false;
  void nextTick(() => (kind === "note" ? treeRef.value?.newNote() : treeRef.value?.newFolder()));
}

function openSearch(): void {
  // Open or focus; never toggles closed (search-panel.md). Esc closes.
  // Where Esc goes back to: from before the panel opened, or before this press brought its hidden pane up.
  const brings = collapsed("context") && flyover.value !== "context";
  // A docked pane the user had closed: what had focus when the panel opened before is not where it is now.
  const wasShut = !collapsed("context") && shut.context;
  if (!searchOpen.value || brings || wasShut) focusBeforeSearch = document.activeElement as HTMLElement | null;
  if (brings) searchBrought = true;
  searchOpen.value = true;
  reveal("context");
  void nextTick(() => searchRef.value?.focus());
}

function closeSearch(): void {
  searchOpen.value = false;
  const back = focusBeforeSearch;
  focusBeforeSearch = null;
  const brought = searchBrought; // both are about this search only: the next one starts clean
  searchBrought = closedByHit = false;
  if (flyover.value === "context") {
    // A flyover that was already up stays: only the search closes, and focus returns to the backlinks.
    if (!brought) return void nextTick(() => backlinksRef.value?.focus());
    hide("context");
  }
  void nextTick(() => {
    // What cannot take the focus back (a hidden pane's element, <body>, and the editor's shadow host, which is
    // what the document names while the caret is in the editor) leaves it to what is open.
    const target = back && back !== document.body && back.isConnected && !back.shadowRoot ? back : null;
    target?.focus();
    // The panel and what was focused in it are gone by now: only <body> means the focus has nowhere to be.
    if (document.activeElement && document.activeElement !== document.body) return;
    focusDocument();
    keepFocusOffBody();
  });
}

/**
 * Opens `path` in the editor, optionally at a located block (backlinks and
 * search jump-to-block). The previous note's unsaved edits are flushed first by
 * `loadNote`; if they cannot be saved the note is not replaced. An `asset`
 * hit opens in the viewer pane whatever its format (FR-BIN-06, FR-BIN-19).
 */
async function openNote(
  path: string,
  block: BlockLocation | null = null,
  heading: SwitcherHeading = null,
  asset: AssetHit | null = null,
  keepFocus = false,
): Promise<string | null> {
  clearApproximateMark(); // it was about the place opened before this one
  if (wait && wait.next !== null) chooseWhileWaiting(path, asset, keepFocus);
  // A switch waits on: a note that needs no save is something else done. One that needs it gives it up (installFile).
  else if (wait) wait.untouched = false;
  chosenKeepingFocus = keepFocus;
  const waiting = hydration.pane;
  if (waiting?.path === path && waiting.phase === "downloading") {
    // Already on its way (or being read on arrival): only where to land changes. Bumping `openSeq` here
    // would discard that read and leave the pane waiting for ever.
    // A plain open of the same file keeps an asset bound for the viewer out of the editor.
    pendingTarget = { block, heading, asset: asset ?? (block || heading ? null : pendingTarget.asset) };
    return null;
  }
  const seq = ++openSeq;
  downloaded = null;
  pendingTarget = { block, heading, asset };
  // Nothing to fetch for a format with no viewer: its pane says so without the file's bytes.
  if (waiting?.path === path && (asset === null || isViewerPath(path))) {
    // Opening it again is an explicit open: one download, not a second one while it runs.
    void startDownload(path);
    return null;
  }
  if (waiting) hydration.close();
  if (asset !== null || isViewerPath(path)) {
    // FR-BIN-11/12: a PDF or image opens in the viewer; the editor (and its buffer) stay mounted.
    showInViewer(path);
    return null;
  }
  if (loading) {
    try {
      await loading;
    } catch {
      // The load that failed has said so; this open goes on.
    }
    if (seq !== openSeq) return null;
  }
  if (path === store.openNote) return showOpenNote(path, seq, block, heading, keepFocus);
  return readIntoEditor(path, seq);
}

/** A second choice while a note waits for a save: the last one counts (editor.md). */
function chooseWhileWaiting(path: string, asset: AssetHit | null, keepFocus: boolean): void {
  const w = wait!;
  // A downloaded note that waits, chosen again: its pane is still up, and it stays the choice.
  if (path === w.next && hydration.pane?.path === path) {
    w.untouched = true;
    if (w.saying) showWaitLine(!keepFocus);
    return;
  }
  const needsNoSave =
    asset !== null || isViewerPath(path) || hydration.pane?.path === path || path === w.current;
  if (needsNoSave) {
    giveUpNote(); // the note chosen before is not opened; choosing the open one again is *Stay on this note*
    return;
  }
  editorRef.value?.giveUpLoad(); // the load for the earlier choice installs nothing; the save goes on
  loading = null;
  w.next = path;
  w.untouched = true;
  w.keepFocus = keepFocus;
  if (w.saying) showWaitLine(!keepFocus);
}

/** The viewer pane for `path`, at `pendingTarget`'s hit if it has one. */
function showInViewer(path: string): void {
  const hit = pendingTarget.asset;
  viewing.value = path;
  viewerHit.value = hit && { ...hit };
  if (hit?.place && hit.approximate) store.setMark(APPROXIMATE_FILE_MARK);
}

const APPROXIMATE_FILE_MARK = "approximate location \u2014 this file may have changed since it was indexed";
const APPROXIMATE_NOTE_MARK = "approximate location \u2014 this note has changed since it was indexed";

/** Takes the "approximate location" messages off the status strip, and leaves the others. */
function clearApproximateMark(): void {
  const marks = store.marksText.split(" \u00b7 ");
  const kept = marks.filter((mark) => mark !== APPROXIMATE_FILE_MARK && mark !== APPROXIMATE_NOTE_MARK);
  if (kept.length !== marks.length) store.setMark(kept.join(" \u00b7 "));
}

/** The viewer pane's Download, for a file with no viewer: an explicit open that returns to the same pane. */
function downloadShown(path: string, bytes: number): void {
  if (wait && wait.next !== null) giveUpNote(); // the last choice counts
  ++openSeq; // a note still being read must not take the pane over
  downloaded = null;
  pendingTarget = { block: null, heading: null, asset: viewerHit.value ?? { place: null, approximate: false } };
  void startDownload(path, bytes);
}

/**
 * The note the editor already holds (NFR-REL-01, FR-VLT-04). With unsaved edits the buffer is current and
 * nothing is read: a read can return older text, and a reload drops the undo history. A clean buffer is
 * compared with the file, and loaded from it only if the text differs (an external change that no event
 * brought) or the note was removed and is back, and only if nothing touched the buffer while the read ran.
 * A read that fails is said, and the buffer stays.
 *
 * A note removed and back also leaves the editor refusing to save, and only `loadNote` lifts that. With
 * unsaved edits it is called on the buffer's own text: it saves them first, and the compare then installs
 * what is on disk with its hash.
 */
async function showOpenNote(
  path: string,
  seq: number,
  block: BlockLocation | null,
  heading: SwitcherHeading,
  keepFocus: boolean,
): Promise<string | null> {
  viewing.value = null;
  const open = editorRef.value;
  if (!open) return null;
  if (!block && !heading && !keepFocus) void nextTick(focusDocument);
  let file: FileContents | null = null;
  let failure: unknown = null;
  const readAgain = async (): Promise<void> => {
    try {
      file = await readFile({ path });
    } catch (error) {
      file = null;
      failure = error;
      if (seq === openSeq) store.setMark(unreadMessage(path, error));
    }
  };
  let touched = bufferTouched;
  if (!editorDirty.value || removedNote === path) await readAgain();
  if (seq !== openSeq) return null;
  const back = file as FileContents | null;
  let unsaved = false;
  if (back && editorDirty.value && removedNote === path) {
    const flushed = (loading = open.loadNote(open.getText(), path, back.hash));
    try {
      unsaved = !(await flushed);
    } finally {
      if (loading === flushed) loading = null;
    }
    if (seq !== openSeq) return null;
    if (unsaved) {
      keptMark.value = `${escapeUntrusted(path)} is back, but your unsaved text could not be saved over what is there now: it is kept here`;
      saveFailureSaid.value = NOT_SAVED_SAID;
    } else {
      touched = bufferTouched;
      await readAgain();
      if (seq !== openSeq) return null;
    }
  }
  const read = file as FileContents | null;
  const text = open.getText();
  const same = read !== null && textFromString(read.text).toString() === text;
  // Typed, saved or changed outside during the read: the file as read may be older than the buffer.
  if (read && !unsaved && touched === bufferTouched && (!same || removedNote === path)) return installFile(read, seq);
  if (!block && !heading) return text;
  // The index counts bytes of the file, so a position is exact only in the file's own text.
  const source = read && same ? read.text : text;
  await nextTick();
  if (block) {
    const position = locateBlock(source, read && same ? read.hash : null, block);
    jumpTo(open, position.offset);
    // With no read there is nothing to check the hash against; the failure already on the strip stays.
    if (position.approximate && failure === null) store.setMark(APPROXIMATE_NOTE_MARK);
  }
  if (heading) jumpTo(open, headingDocOffset(source, heading.byteStart, heading.text));
  return text;
}

/** Why the open note could not be read again. The buffer stays, so this says what it now is. */
function unreadMessage(path: string, error: unknown): string {
  const name = escapeUntrusted(path);
  const kind = isIpcError(error) ? error.kind : null;
  const why =
    kind === "not_local"
      ? `${name} is online only now`
      : kind === "not_utf8"
        ? `${name} is not UTF-8 text now`
        : `could not read ${name} again (${JSON.stringify(error)})`;
  return `${why}: the text shown is what was last read`;
}

/** The ordinary open: `read_file` without `hydrate`, then install the buffer at `pendingTarget`. */
async function readIntoEditor(path: string, seq: number, afterDownload = false): Promise<string | null> {
  if (!editorRef.value) return null;
  try {
    const file = await readFile({ path });
    if (seq !== openSeq) return null; // a later open has the pane
    return await installFile(file, seq, afterDownload);
  } catch (error) {
    if (seq !== openSeq) return null; // a later choice has the pane: nothing is said of this one
    endNoteWait(); // the note chosen cannot be read: nothing waits for the save for it
    if (isIpcError(error) && error.kind === "not_local") {
      if (afterDownload) hydration.offer(path);
      else void startDownload(path);
      return null;
    }
    if (afterDownload) {
      hydration.fail(path, error); // the pane says why, with Retry
      return null;
    }
    hydration.reset();
    store.setMark(`could not open ${path}: ${JSON.stringify(error)}`);
    return null;
  }
}

/** Opens the editor turned down because the text it holds could not be saved. */
let refusedOpens = 0;

/** Puts what was read into the editor and lands at `pendingTarget`. */
async function installFile(file: FileContents, seq: number, afterDownload = false): Promise<string | null> {
  const editor = editorRef.value;
  if (!editor) return null;
  const coming = (incoming = { path: file.path, removed: false });
  const current = store.openNote;
  // The load saves the note held first, and waits with no end: said from here, so that a slow read does not count.
  if (current !== null && current !== file.path && editor.hasUnsaved()) {
    // The last choice counts. Not once the folder dialog is open: the switch waits for nothing then.
    if (wait && wait.next === null) giveUpSwitch();
    if (!wait) startWait(current, file.path, chosenKeepingFocus);
  }
  /** The save came back after the line, and the person has moved on: the note held stays. */
  let declined: SaveWait | null = null;
  const proceed = (): boolean => {
    if (!wait || !wait.lineUp || wait.untouched) return true;
    declined = wait;
    return false;
  };
  const load = (loading = editor.loadNote(file.text, file.path, file.hash, proceed));
  let loaded: boolean;
  try {
    loaded = await load;
  } finally {
    if (loading === load) loading = null;
  }
  // The wait is over whatever came of it (a superseded download has no pane of its own left).
  if (seq === openSeq) {
    hydration.reset();
    endNoteWait();
  }
  if (!loaded && declined) {
    const held = declined as SaveWait;
    refusedOpens += 1;
    switchSaid.value = noteSavedNow(escapeUntrusted(held.current), escapeUntrusted(held.next ?? file.path));
    return null;
  }
  if (!loaded) {
    // A later open supersedes this load, which is not a failed save.
    if (seq === openSeq) {
      refusedOpens += 1;
      notOpened.value = true;
      saveFailureSaid.value = NOT_SAVED_SAID;
    }
    return null;
  }
  // The editor keeps its own text when that was written while the file was being loaded over it.
  const held = editor.baseHash();
  const kept = held !== null && held !== file.hash;
  if (kept) file = { ...file, text: editor.getText(), hash: held };
  // Loading saved whatever the buffer held.
  keptMark.value = null;
  notOpened.value = false;
  // The editor holds this note now, whatever was opened meanwhile.
  store.setOpenBuffer(file.path, file.hash);
  missingNote.value = null;
  removedNote = coming.removed ? file.path : null;
  if (seq !== openSeq) return null; // a later open has the pane: no switch, caret or message
  viewing.value = null;
  const { block, heading } = pendingTarget;
  if (block) {
    // Exact while the file still has the hash the block was indexed at; by `ord`
    // (and said so) when it has changed since (architecture.md §4.5).
    // A kept text is not the file's own bytes (its line ends are `\n`), so no position in it is exact.
    const position = locateBlock(file.text, kept ? null : file.hash, block);
    jumpTo(editor, position.offset, !afterDownload);
    if (position.approximate) store.setMark(APPROXIMATE_NOTE_MARK);
  } else if (heading) {
    jumpTo(editor, headingDocOffset(file.text, heading.byteStart, heading.text), !afterDownload);
  } else if (pendingTarget.link) {
    // A followed link opens at the top, or at the place it names, also when the file had to be downloaded first.
    const { subpath } = pendingTarget.link;
    jumpTo(editor, 0, !afterDownload);
    if (subpath !== null) landAtPlace(editor, file.path, file.text, subpath, !afterDownload);
  }
  return file.text;
}

/**
 * One explicit open of an online-only file: `hydrate`, then the ordinary open (ADR-0018 Amendment 1).
 * Called only from the user's own open, Download or Retry. It takes no focus when it finishes.
 */
async function startDownload(path: string, size: number | null = null): Promise<void> {
  // `true` only while this is still the pane waited on: every other open closes or replaces it.
  if (!(await hydration.download(path, size))) return;
  downloaded = path;
  if (pendingTarget.asset !== null || isViewerPath(path)) {
    showInViewer(path);
    hydration.reset(); // the viewer mounts afresh and reads `asset_info`
    return;
  }
  await readIntoEditor(path, openSeq, true);
}

/** `asset_info` said online only. Freed under an open viewer is not an open: offer, do not download. */
function onViewerNotLocal(path: string, bytes: number, restart: boolean): void {
  if (restart || downloaded === path) hydration.offer(path, bytes);
  else void startDownload(path, bytes);
}

/** A row of the online-only list: the same explicit open as anywhere else. */
function openListed(path: string, size: number): void {
  // The panel has closed under the focused button. A new pane is focused by the watcher below.
  if (hydration.pane?.path === path || path === store.openNote) void nextTick(focusDocument);
  if (hydration.pane?.path === path && hydration.pane.phase === "downloading") {
    if (wait?.next === path) chooseWhileWaiting(path, null, false);
    return;
  }
  if (wait && wait.next !== null) giveUpNote(); // the last choice counts
  // The editor already holds it: re-reading would replace the buffer and its undo history.
  if (path === store.openNote) {
    if (viewing.value !== null || hydration.pane) void openNote(path);
    return;
  }
  if (isViewerPath(path)) {
    void openNote(path);
    return;
  }
  ++openSeq;
  downloaded = null;
  pendingTarget = { block: null, heading: null, asset: null };
  void startDownload(path, size);
}

/** `Open` in the list of notes Serat could not read (#402): the note, with focus in the editor. */
async function openUnreadNote(path: string, fromSearch: boolean): Promise<void> {
  const refusals = refusedOpens;
  const dropped = droppedChoices;
  if (path !== store.openNote || viewing.value !== null || hydration.pane) await openNote(path);
  if (dropped !== droppedChoices) return;
  if (refusals !== refusedOpens) {
    // The open note cannot be saved: nothing was opened, and a flyover stays, with the focus.
    if (flyover.value === "context") focusPane("context");
    else focusDocument();
    keepFocusOffBody();
    return;
  }
  // In a small window the flyover would cover the note. From the search line this is opening a hit: `Context`
  // then shows the results again, and one Esc still closes what the search brought up.
  if (fromSearch && flyover.value === "context") closedByHit = true;
  hide("context");
  await nextTick();
  focusDocument();
  keepFocusOffBody();
}

/** The editor, or what stands in for it: the online-only pane or the viewer. */
function focusDocument(): void {
  if (hydration.pane) onlineOnlyRef.value?.focus();
  else if (viewing.value !== null) viewerRef.value?.focus();
  else {
    // The compare view lies over the editor: what is typed there would change a note nobody sees (#418).
    const compare = compareView();
    if (compare) compare.focus();
    else editorRef.value?.focus();
  }
}

/* The browser runs its own undo wherever the focus is, and sends the editor `beforeinput` for it: with the note
   covered that would change what nobody sees (#427). Only what is sent to the editor is stopped: a text field
   anywhere else, the viewers' own in the editor column included, keeps its undo. */
function onHistoryInput(event: InputEvent): void {
  if (!event.inputType.startsWith("history") || !noteCover()) return;
  if (!(event.target as Element | null)?.closest?.(".cm-editor-host")) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}

/* The compare view is the editor's own and says nothing when it closes. While the palette is open, a change in
   the editor column makes it ask again. */
const columnChanges = ref(0);
let columnWatch: MutationObserver | null = null;

/** What the editor column shows in the note's place, if anything: the one answer to "is the note covered". */
function noteCover(): NoteCover | null {
  void columnChanges.value;
  if (hydration.pane || viewing.value !== null) return "replaced";
  return compareView() ? "compare" : null;
}

const blockedByCover = (command: Command): string | null => coveredReason(command, noteCover());

/** The tree's menu asks as the palette does. */
function insertLinkBlocked(): string | null {
  const cover = noteCover();
  return cover && COVER_REASON[cover];
}

/** The editor's compare view while it is open; it is in the light DOM of the editor column. */
function compareView(): HTMLElement | null {
  return document.querySelector<HTMLElement>('.editor-column [data-testid="external-compare"]');
}

/** A jump within a note takes the editor's focus; with the compare view open, the view has it back. */
type Jumper = Pick<InstanceType<typeof CodeMirrorEditor>, "revealOffset">;
function jumpTo(editor: Jumper, ...to: Parameters<Jumper["revealOffset"]>): void {
  editor.revealOffset(...to);
  if (to[1] !== false) compareView()?.focus();
}

// The host note was closed or replaced: nothing waits in its placeholders any more.
watch(
  () => store.openNote,
  () => hydration.releaseEmbeds(),
);

/** The embed the palette's download commands act on, when no pane stands in the editor's place. */
function embedTarget(): { path: string; phase: string } | null {
  if (hydration.pane || viewing.value !== null) return null;
  const path = editorRef.value?.onlineEmbedAtCaret() ?? null;
  const record = path === null ? undefined : hydration.embeds[path];
  return path !== null && record ? { path, phase: record.phase } : null;
}

// Before the DOM changes: a pane appearing where focus was about to be hidden (the editor or viewer), or
// after an open that left focus nowhere, takes it. Restoring at launch (`openSeq` 0) takes nothing.
// A download's arrival moves no focus at all.
watch(
  () => hydration.pane?.path,
  async (path) => {
    if (path === undefined) return;
    const at = document.activeElement;
    // The list panel closes on Open, so a focused row button is about to go too.
    const hidden = !!at?.closest(".editor-column, .not-local-panel") || (at === document.body && openSeq > 0);
    if (!hidden) return;
    await nextTick();
    onlineOnlyRef.value?.focus();
  },
);

/** A backlink or search hit: one in an asset takes focus to the viewer. */
async function openFromPane(hit: { path: string; block: BlockLocation | null; asset?: AssetHit | null }): Promise<void> {
  const refusals = refusedOpens;
  await openNote(hit.path, hit.block, null, hit.asset ?? null);
  if (refusals !== refusedOpens) return; // as above
  // As from the tree's flyover: an opened hit closes it, and focus goes to what was opened.
  const covered = flyover.value === "context";
  if (covered) closedByHit = true;
  hide("context");
  if (covered && !(hit.block && hydration.pane)) {
    await nextTick();
    focusDocument();
  } else if (hit.asset) {
    await nextTick();
    focusDocument();
  } else if (hit.block && hydration.pane) {
    await nextTick();
    onlineOnlyRef.value?.focus();
  }
}

// Following a link (#439; FR-EDT-03, FR-NAV-04; editor.md, "Following a link"). Everything a link does to the
// app is here: the link itself is read and resolved in the editor.

/** A link that was resolved to `path`: open it at `subpath` and hand it the keyboard. Unsaved text is saved
 * first, by the same path as a click in the tree (`openNote`). */
async function followTo(path: string, subpath: string | null = null): Promise<void> {
  // The note the editor shows keeps its buffer and undo history: `showOpenNote` reads it only when clean, and
  // installs only what was changed outside.
  const here = path === store.openNote && viewing.value === null && !hydration.pane;
  const opened = openNote(path);
  // Read after the call: giving up a note that was waiting, which the call does at once, is no refusal of this one.
  const refusals = refusedOpens;
  const seq = openSeq;
  if (!here) pendingTarget.link = { subpath };
  await opened;
  if (seq !== openSeq || refusals !== refusedOpens) return;
  await nextTick();
  focusDocument();
  const held = editorRef.value;
  if (!here || !held) return;
  if (subpath === null) store.setMark("this note is already open");
  else landAtPlace(held, path, held.getText(), subpath, true);
}

/** Puts the caret at the heading or block a link names, and marks it; says when the note has none. */
function landAtPlace(
  editor: InstanceType<typeof CodeMirrorEditor>,
  path: string,
  text: string,
  subpath: string,
  focus: boolean,
): void {
  const block = blockOffsetsById(text, subpath);
  const at = headingOffsetByName(text, subpath);
  if (block) {
    jumpTo(editor, block.caret, focus, block.top);
    editor.arrive(block.top, block.caret, subpath);
  } else if (at !== null) {
    jumpTo(editor, at, focus);
    editor.arrive(at, at, subpath);
  } else {
    const name = path.slice(path.lastIndexOf("/") + 1).replace(/\.md$/i, "");
    const what = subpath.startsWith("^") ? "block" : "heading";
    store.setMark(`${escapeUntrusted(name)} has no ${what} \u201C${escapeUntrusted(subpath)}\u201D`);
  }
}

/*
 * Quick switcher (⌘O, FR-NAV-01) and command palette (⌘K, FR-NAV-06). The two
 * overlays are mutually exclusive. Every user-invocable action lives in ONE
 * registry (architecture.md §9.3, editor/commands.ts): the editor adds its own
 * commands to it, this file adds the global ones, the palette lists it, and the
 * global chords below are matched against its effective bindings.
 */
const commands = new CommandRegistry();
commands.onOverrideRefused((ids) =>
  store.setMark(`keybinding ignored (already used by another command): ${ids.join(", ")}`),
);
provide(COMMANDS_KEY, commands);

/** The tree menu's accelerators are the registry's effective bindings, so they follow a rebinding. */
const bindingsVersion = ref(0);
const unsubscribeBindings = commands.subscribe(() => (bindingsVersion.value += 1));
const treeMenuBindings = computed(() => {
  void bindingsVersion.value;
  return {
    "new-note": commands.effectiveBinding("tree.newNote"),
    "new-folder": commands.effectiveBinding("tree.newFolder"),
    "insert-link": commands.effectiveBinding(TREE_INSERT_LINK_ID),
    rename: "F2", // fixed (file-tree.md keyboard map), not a registry command
  };
});
const mac = detectPlatform() === "mac";
const switcherOpen = ref(false);
const paletteOpen = ref(false);
watch(paletteOpen, (open) => {
  columnWatch?.disconnect();
  const column = document.querySelector(".editor-column");
  if (!open || !column) return;
  columnWatch = new MutationObserver(() => (columnChanges.value += 1));
  columnWatch.observe(column, { childList: true, subtree: true });
});
const livePreview = ref(true);
/** Whether the editor shows its note whole as plain text (#398). */
const plainText = ref({ shown: false, opening: 0 });

function openSwitcher(): void {
  paletteOpen.value = false;
  switcherOpen.value = true;
}

function openPalette(): void {
  switcherOpen.value = false;
  paletteOpen.value = true;
}

async function onSwitcherOpen(payload: {
  path: string;
  newTab: boolean;
  heading: { text: string; byteStart: number } | null;
}): Promise<void> {
  switcherOpen.value = false; // `newTab` is ignored: there are no tabs in P1
  const dropped = droppedChoices;
  await openNote(payload.path, null, payload.heading);
  if (dropped !== droppedChoices) return;
  await nextTick();
  focusDocument();
}

async function onPaletteRun(id: string): Promise<void> {
  paletteOpen.value = false;
  await nextTick(); // focus returns to the opener first; the command may then move it
  const command = commands.get(id);
  // Asked again: the cover may have come while the palette was open.
  const reason = (command && blockedByCover(command)) ?? (await commands.execute(id, editorRef.value?.getView() ?? null));
  if (reason !== null) store.setMark(reason);
}

/** A toggle made before `get_ui_settings` answers wins over the stored value. */
let toggledByUser = false;
function toggleLivePreview(): void {
  toggledByUser = true;
  livePreview.value = !livePreview.value;
  void setLivePreview({ enabled: livePreview.value }).catch(() => undefined);
}

const THEME_NOT_SAVED = "theme not saved: it applies until Serat closes";

/** System, Light, Dark, in turn (NFR-USE-03, US-38). The choice applies even when it cannot be stored. */
async function cycleTheme(): Promise<void> {
  const write = theme.cycle(); // the mode has changed when this returns
  const change = ++themeChange;
  // Light and Dark are known now. System's parenthesis is not until the native theme is lifted (below).
  if (theme.mode !== "system") themeAnnouncement.value = themeText.value;
  const saved = await write.then(
    () => true,
    () => false,
  );
  if (!saved) store.setMark(THEME_NOT_SAVED);
  if (theme.mode === "system" && change === themeChange) {
    await theme.systemSettled();
    if (change === themeChange) themeAnnouncement.value = themeText.value;
  }
  if (!saved) return;
  // A later save stored the current choice, so the earlier notice no longer holds.
  if (store.marksText.includes(THEME_NOT_SAVED)) {
    store.setMark(store.marksText.split(" · ").filter((mark) => mark !== THEME_NOT_SAVED).join(" · "));
  }
}

/* The theme control's copy (index-state-copy.md, "The theme control"). */
/** What System resolved to; `null` for Light and Dark, which need no parenthesis. */
const themeResolved = computed(() => (theme.mode === "system" ? (theme.dark ? "dark" : "light") : null));
const themeText = computed(
  () => `Theme: ${THEME_LABELS[theme.mode]}${themeResolved.value ? ` (${themeResolved.value})` : ""}`,
);
const themeName = computed(() => `${themeText.value}. Switch to ${THEME_LABELS[NEXT_THEME[theme.mode]]}`);
/** Written only by a user's change, never by hydration or the OS. */
const themeAnnouncement = ref("");
/** Counts the user's changes, so a superseded one is not announced late. */
let themeChange = 0;

/** True once the launch vault (or its absence) has been read, so the empty state never flashes at launch. */
const bootRead = ref(false);
/** US-01: no vault is open (launch without one, or after a failed open, #103). */
const noVault = computed(() => bootRead.value && (store.vaultRoot === null || !store.vaultOpen));

/** #80's rule: the editor closes any buffer of the previous vault BEFORE the new id is adopted. */
function resetForNewVault(): void {
  ++openSeq;
  endWait();
  hydration.resetVault(); // closing the vault cancels its downloads in the backend
  editorRef.value?.closeNote();
  editorRef.value?.thaw(); // frozen since the closing ack; the new vault starts editable
  store.setOpenBuffer(null, null);
  viewing.value = null;
  editorDirty.value = false;
  clearSaveFailure(); // the old note's lines; text it could not write is reported as lost
}

/** The one adopt path, shared by `vault://opened` and `choose_vault`'s own answer (either may arrive first). */
function adoptOpened(opened: VaultOpened): void {
  if (opened.vault_id && opened.vault_id !== store.vaultId) {
    resetForNewVault();
    closingAsked = false;
    endSwitchWait();
    switchRefused.value = null;
    switchSaid.value = "";
  }
  store.vaultOpened(opened);
}

// --- After a page reload (architecture §3.4; task #391) -------------------

/** `vault://opened` has been seen on this page: what `index_status` says of the vault is then not used. */
let openedSeen = false;
/** The page learnt from `index_status` that the vault open is not the one `BootInfo` named. */
let bootOutdated = false;
let askingStatus = false;
let askStatusAgain = false;

async function askStatus(): Promise<void> {
  if (askingStatus) {
    askStatusAgain = true; // the event is remembered, not dropped
    return;
  }
  askingStatus = true;
  try {
    do {
      askStatusAgain = false;
      const status = await indexStatus();
      if (disposed) return;
      if (!openedSeen) {
        // An id always comes with its root; no vault has neither.
        if (status.vault_id && status.root !== undefined && status.vault_id !== store.vaultId) {
          await adoptReloaded({ vault_id: status.vault_id, root: status.root, index: status.state });
        } else if (status.vault_id === "" && store.vaultId !== null) {
          bootOutdated = true;
          resetForNewVault();
          store.openFailed();
          treeRef.value?.clear();
        }
      }
      store.adoptFromIndexStatus(status.vault_id);
      // The poll carries the count like the event does (task #35); one store entry for both.
      if (store.statusBelongsHere(status.vault_id)) store.applyIndexStatus(status, "poll");
    } while (askStatusAgain && !openedSeen);
  } catch {
    // Late subscribers catch up by the next event.
  } finally {
    askingStatus = false;
  }
}

/** The vault that is open is not the one `BootInfo` named: adopted as a switch is, unless the note typed into
 * cannot be saved, which then stays and belongs to the vault there is. */
async function adoptReloaded(opened: VaultOpened): Promise<void> {
  bootOutdated = true;
  ++openSeq;
  const saved = (await editorRef.value?.saveAll()) ?? true;
  if (openedSeen || disposed) return;
  if (saved) {
    resetForNewVault();
    store.vaultOpened(opened);
  } else {
    store.vaultOpened(opened);
    editorRef.value?.adoptVaultId(opened.vault_id);
    notOpened.value = true;
    saveFailureSaid.value = NOT_SAVED_SAID;
  }
  treeRef.value?.reopen();
}

let openingVault = false;
let chosenKeepingFocus = false;
/** `vault.open` (US-01, FR-VLT-01): the native folder dialog runs in the backend; the webview sends no path. */
async function openVaultDialog(): Promise<void> {
  if (openingVault) {
    // Chosen again while a save is waited for: the line at once, and no second save or wait (#441).
    if (wait && wait.next === null) {
      giveUpPendingNote();
      wait.untouched = true;
      showWaitLine(true);
    }
    return;
  }
  if (wait) giveUpNote(); // the switch replaces the wait for another note
  openingVault = true;
  const attempt = ++switchAttempt;
  const before = store.vaultId;
  switchSaid.value = "";
  switchRefused.value = null;
  const current = store.openNote;
  if (current !== null && editorRef.value?.hasUnsaved()) {
    giveUpPendingNote(); // the later choice wins, for a note still being read or downloaded too
    startWait(current, null);
  }
  // A switch that cannot succeed is refused before the dialog opens (#151, #390).
  const unsafe = (await editorRef.value?.unsafeToClose(() => attempt !== switchAttempt)) ?? null;
  if (attempt !== switchAttempt) return; // given up: the answer opens nothing
  const waited = wait;
  endWait();
  const behind = !!waited && waited.lineUp && !waited.untouched;
  if (unsafe !== null) {
    showSwitchRefusal(unsafe, !waited || waited.untouched);
    openingVault = false;
    return;
  }
  if (behind) {
    switchSaid.value = vaultSavedNow(escapeUntrusted(waited.current));
    openingVault = false;
    return;
  }
  try {
    const opened = await chooseVault();
    if (opened) {
      adoptOpened(opened); // null = cancelled: nothing changes
      treeRef.value?.reopen(); // from the ANSWER, when the new vault is installed; the event comes earlier
    }
  } catch (e) {
    // The editor is writable again by `app://closing-cancelled`, never by this answer: the two are not ordered.
    if (isIpcError(e) && e.kind === "vault_not_closed") {
      showSwitchRefusal(editorRef.value?.switchRefusal() ?? null);
      return;
    }
    // `Err` after `vault://opened` means the window has no vault open (#103): reset, then drop every event.
    if (store.vaultId !== before) {
      resetForNewVault();
      store.openFailed();
      treeRef.value?.clear(); // no vault: the old vault's rows must not sit under "No vault open"
    }
    store.setMark(`could not open the vault: ${JSON.stringify(e)}`);
  } finally {
    endSwitchWait();
    openingVault = false;
  }
}

/** Global, view-less commands (`when` unset), in CodeMirror key notation. */
function registerCommands(): Array<() => void> {
  return [
    // No default chord; available with or without a vault open (no `unavailable`).
    commands.register({ id: "vault.open", name: "Open vault…", exec: () => openVaultDialog() }),
    commands.register({ id: "switcher.open", name: "Open quick switcher", defaultBinding: "Mod-o", exec: openSwitcher }),
    commands.register({ id: "palette.open", name: "Open command palette", defaultBinding: "Mod-k", exec: openPalette }),
    commands.register({ id: "search.open", name: "Search vault", defaultBinding: "Mod-Shift-f", exec: openSearch }),
    commands.register({
      id: "tree.focus",
      name: "Focus file tree",
      defaultBinding: "Mod-1",
      exec: () => {
        reveal("tree");
        void nextTick(() => treeRef.value?.focusTree());
      },
    }),
    commands.register({ id: "tree.newNote", name: "New note", defaultBinding: "Mod-n", exec: () => startCreate("note") }),
    commands.register({ id: "tree.newFolder", name: "New folder", defaultBinding: "Mod-Shift-n", exec: () => startCreate("folder") }),
    registerTreeInsertLink(commands, () => treeRef.value),
    // No default chord (theming study task 5): the palette and the status strip.
    commands.register({ id: "theme.cycle", name: "Theme: System / Light / Dark", exec: () => cycleTheme() }),
    // No default chord (§9.3, components.md §7): reachable from the strip button and the palette.
    commands.register({
      id: "vault.refused-names",
      name: "Show names not shown",
      unavailable: () => (store.refusedNames === null ? "Open a vault first" : store.refusedNames === 0 ? "Every name can be shown" : null),
      exec: () => void refusedRef.value?.open(),
    }),
    // No default chord (type-warnings.md "The command"). Under the compare view the bar stays in sight; a viewer or
    // the online-only pane hides it with the note, and there is then nothing to show.
    commands.register({
      id: "note.type-warnings",
      name: "Show type warnings",
      unavailable: () => (store.openNote === null || noteCover() === "replaced" ? COVER_REASON.replaced : null),
      exec: () => void nextTick(() => void warningsRef.value?.show()),
    }),
    commands.register({
      id: "vault.unread-notes",
      name: "Show notes Serat could not read",
      unavailable: () =>
        noVault.value
          ? "Open a vault first"
          : store.unreadNotes === null
            ? notCounted(store.indexState?.kind === "unavailable")
            : store.unreadNotes === 0
              ? "No notes to show"
              : null,
      exec: () => void refusedRef.value?.open({ forNotes: true }),
    }),
    commands.register({
      id: "vault.online-only",
      name: "Show files online only",
      unavailable: () => (!store.notLocal ? "No online-only files to show" : null),
      exec: () => void notLocalRef.value?.open(),
    }),
    commands.register({ id: "view.toggle-tree", name: "Toggle file tree", defaultBinding: "Mod-b", exec: () => togglePane("tree") }),
    commands.register({ id: "view.toggle-context", name: "Toggle context pane", defaultBinding: "Mod-.", exec: () => togglePane("context") }),
    commands.register({
      id: "vault.retry-index",
      name: "Try the search index again",
      unavailable: () => {
        if (store.vaultRoot === null) return "Open a vault first";
        if (store.indexState?.kind === "ready") return "Search is not off";
        return store.indexState?.kind === "unavailable" && !store.indexTry ? null : "The index is already being opened";
      },
      exec: () => void store.retryIndex("strip"),
    }),
    commands.register({ id: "editor.focus", name: "Focus editor pane", defaultBinding: "Mod-2", exec: () => focusDocument() }),
    commands.register({
      id: "file.download",
      name: "Download online-only file",
      unavailable: () => {
        const phase = hydration.pane?.phase ?? embedTarget()?.phase;
        return phase === "online" || phase === "failed" || (hydration.pane && phase === "error") ? null : "No online-only file here";
      },
      exec: () => {
        const embed = embedTarget();
        if (hydration.pane) void startDownload(hydration.pane.path);
        else if (embed) hydration.downloadEmbed(embed.path);
      },
    }),
    commands.register({
      id: "file.download-cancel",
      name: "Cancel download",
      unavailable: () =>
        (hydration.pane?.phase ?? embedTarget()?.phase) === "downloading" ? null : "No download is running here",
      exec: () => {
        const embed = embedTarget();
        if (embed) hydration.cancelPath(embed.path);
        else hydration.cancel();
      },
    }),
    commands.register({
      id: "backlinks.focus",
      name: "Focus backlinks",
      defaultBinding: "Mod-3",
      exec: () => {
        reveal("context");
        void nextTick(() => backlinksRef.value?.focus());
      },
    }),
  ];
}
const disposeCommands = registerCommands();

/** `Try again` or its panel is gone with the state it was for (#394), or the panel of an index that was behind
 * (#423): the document, which a viewer or the online-only pane is with or without a note, or the workspace when
 * nothing is open there. */
function focusAfterRetry(): void {
  if (store.openNote !== null || viewing.value !== null || hydration.pane) focusDocument();
  keepFocusOffBody();
}

/** The panel's button is gone (the count fell to none): focus goes to the tree's selected row, or the editor when compact. */
function focusAfterRefused(): void {
  // the tree has no collapse control yet; below the compact breakpoint it is hidden unless its flyover is open
  if (collapsed("tree") ? flyover.value !== "tree" : shut.tree) focusDocument();
  else treeRef.value?.focusTree();
  keepFocusOffBody();
}

/** Focus is never dropped to <body>: if what was asked to take it could not, the workspace itself does. It is
 * made focusable only for this, so a click on blank workspace never lands on it (that would change the
 * relatedTarget overlays see). */
function keepFocusOffBody(): void {
  void nextTick(() => {
    if (document.activeElement !== document.body && document.activeElement) return;
    const main = document.querySelector<HTMLElement>("main.workspace");
    if (!main) return;
    main.setAttribute("tabindex", "-1");
    main.focus();
    main.addEventListener("blur", () => main.removeAttribute("tabindex"), { once: true });
  });
}

function onInsertLink(payload: { path: string; text: string }): void {
  const cover = noteCover();
  // By chord or menu: nothing is inserted, opened or closed, and focus stays where it is, in the tree.
  if (cover) store.setMark(COVER_INSERT_LINE[cover]);
  else if (!editorRef.value?.insertAtCursor(payload.text)) store.setMark("Open a note first to insert a link.");
}

/**
 * Global chords (components.md §7), matched against the registry's effective
 * bindings so a rebinding changes behaviour, not just the palette's chip.
 * ⌘N / ⌘⇧N are the registry's `tree.newNote` / `tree.newFolder`.
 */
function onGlobalKeydown(event: KeyboardEvent): void {
  if (event.defaultPrevented) return; // the editor's keymap already took it (mac emacs Ctrl-k/o/n)
  const mod = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (!mod || event.altKey) return;
  const command = commands.matchGlobal(event, mac);
  if (command) {
    event.preventDefault();
    if (event.repeat && command.id.startsWith("view.toggle-")) return; // held down, a pane would flicker
    void commands.execute(command.id, null);
    return;
  }
}

onMounted(async () => {
  // NFR-PRF-02's harness seam (`bench/editor-latency/tests/subject.ts`,
  // `openNoteForLatencyTest`, task #11/#21): that harness drives the
  // production vite build with the IPC client stubbed (architecture.md
  // §9.3's own words), so it has no `note_opened`/`read_file` round trip to
  // hang a deterministic note-open off. This global, present the instant
  // the editor exists (synchronous, before any `await` in this function —
  // same property as the editor's own synchronous mount), lets the harness
  // load its fixture note directly through `loadNote` and reach the running
  // `EditorView` the same way a real note open would leave it: with a base
  // buffer, saves wired to the (stubbed) IPC adapter, and the reveal rule
  // live. `bench-hash` is a syntactically valid but obviously-fake hash —
  // nothing the harness types triggers a save, so it is never checked.
  //
  // Installed ONLY in a `vite build --mode bench` build (`npm run build:bench`):
  // `import.meta.env.MODE` is replaced at build time, so a release build
  // contains neither the branch nor the global. A shipped app must not expose
  // a window-level "replace the open note's buffer" entry point.
  if (import.meta.env.MODE === "bench") {
    // `path` and `hash` default to the stub's: with the real-IPC arm (task #61) the harness opens a note
    // that exists in a real vault and passes its real path and hash, so saves are real.
    window.__seratBenchOpenNote = (
      text: string,
      path = "__bench__.md",
      hash = "bench-hash-not-a-real-blake3",
    ) => {
      void editorRef.value?.loadNote(text, path, hash);
    };
  }

  // The paint mark, first and synchronous — code-reviewer's SHOULD-FIX on #98's
  // review. This used to run after `await onIndexStatus(...)` below, which is an IPC
  // round trip: the double requestAnimationFrame this schedules could miss the frame
  // that actually painted first and mark a later one, inflating S_shell — ADR-0014's
  // binding Serat term — with time that has nothing to do with painting. Scheduling
  // is synchronous (the rAF pair is registered before this call returns); only
  // *waiting* on the promise it returns happens later, in `hydrateBuffer` below.
  const paintMark = schedulePaintMark(store);
  // A mark that never settles must not leave the bar, and its command, waiting for good.
  const paintWait = setTimeout(releaseAfterPaint, PAINT_WAIT_MS);
  void paintMark.finally(() => {
    clearTimeout(paintWait);
    releaseAfterPaint();
  });
  store.adoptBoot(window.__SERAT_BOOT__?.vault_id);
  store.setVaultRoot(window.__SERAT_BOOT__?.vault ?? null);
  bootRead.value = true;

  // Installed next so the first transition the actor publishes is not lost — mirrors
  // `run`'s ordering in crates/serat-app/src/lib.rs. This IPC round trip runs
  // concurrently with the rAF pair above, not before it: nothing here can delay a
  // mark that was already scheduled on the line above.
  window.addEventListener("keydown", onGlobalKeydown);
  window.addEventListener("keydown", onReloadKeys, true);
  window.addEventListener("beforeunload", onBeforeUnload);
  window.addEventListener("beforeinput", onHistoryInput, true);
  stopWatchingSystemTheme = theme.watchSystem();

  // `editor.live_preview` and the user's `[keybindings]` (FR-PLT-05, NFR-USE-01). Until the
  // answer arrives the defaults hold (live preview on, default bindings), so nothing here
  // sits on the first-paint path. Rebinding UI + `set_keybinding`: task #93.
  getUiSettings()
    .then((settings) => {
      if (!settings) return; // the bench stub answers null
      if (!toggledByUser) livePreview.value = settings.live_preview;
      theme.hydrate(settings.theme); // sets `data-theme` (ordering: stores/theme.ts)
      const refused = commands.setOverrides(settings.keybindings ?? []);
      if (refused.length > 0) {
        store.setMark(`keybinding ignored (already used by another command): ${refused.join(", ")}`);
      }
    })
    .catch(() => undefined);


  // The vault id's sources (architecture 3.4): BootInfo at launch (read synchronously above),
  // `vault://opened` for every later open, and `index_status` for a page that was reloaded after a switch.
  const openedSubscribed = onVaultOpened((opened) => {
    openedSeen = true;
    adoptOpened(opened);
  })
    .then((unlisten) => {
      unlistenVaultOpened = unlisten;
    })
    .catch(() => undefined);

  // The editor applies these; the shell only keeps track of what they mean for a reopen.
  void onExternalChange((change) => {
    if (!store.statusBelongsHere(change.vault_id)) return;
    if (change.kind === "deleted" && incoming?.path === change.path) incoming.removed = true;
    if (change.path !== store.openNote) return;
    bufferTouched += 1;
    if (change.kind === "deleted") removedNote = change.path;
  })
    .then((unlisten) => {
      if (disposed) unlisten();
      else unlistenExternalChange = unlisten;
    })
    .catch(() => undefined);

  unlistenIndexStatus = await onIndexStatus((status) => {
    // An id this page does not know, and no `vault://opened` to explain it: asked again.
    if (!openedSeen && status.vault_id && status.vault_id !== store.vaultId && store.vaultId !== null) void askStatus();
    else if (!openedSeen && status.vault_id && !store.vaultOpen) void askStatus();
    store.adoptFromIndexStatus(status.vault_id);
    if (!store.statusBelongsHere(status.vault_id)) return; // another vault's, or "" between two vaults
    // The count of names the vault refused to list is one status fact (not a per-name error).
    store.applyIndexStatus(status, "event");
  });


  void onHydrating((progress) => {
    if (store.statusBelongsHere(progress.vault_id)) hydration.progress(progress);
  })
    .then((unlisten) => {
      if (disposed) unlisten();
      else unlistenHydrating = unlisten;
    })
    .catch(() => undefined);

  // Late subscribers catch up by polling; the contract has both channels for this reason (architecture §3.4).
  // Asked only once both subscriptions are in place, so that nothing falls between the answer and the events.
  void openedSubscribed.then(askStatus);

  if (editorRef.value) {
    // `hydrateBuffer` reads the note and installs it with `loadNote` in one
    // step, from the bytes that were read (never `getText()`): the editor is
    // read-only until then, so nothing typed can become the base text
    // paired with the on-disk hash (C-04, NFR-REL-01).
    await hydrateBuffer(
      store,
      editorRef.value,
      paintMark,
      (path) => {
        if (openSeq === 0) hydration.offer(path); // the user has not opened anything since launch
      },
      () => bootOutdated,
    );
  }
});

let stopWatchingSystemTheme: (() => void) | null = null;

// Native webview menu: suppressed everywhere except text fields and the editor (nativeMenu.ts).
const removeNativeMenuPolicy = installNativeMenuPolicy();

onUnmounted(() => {
  removeNativeMenuPolicy();
  unsubscribeBindings();
  stopWatchingSystemTheme?.();
  window.removeEventListener("keydown", onGlobalKeydown);
  window.removeEventListener("keydown", onReloadKeys, true);
  window.removeEventListener("beforeunload", onBeforeUnload);
  endSwitchWait();
  endWait();
  window.removeEventListener("beforeinput", onHistoryInput, true);
  columnWatch?.disconnect();
  for (const dispose of disposeCommands.splice(0)) dispose();
  unlistenIndexStatus?.();
  unlistenVaultOpened?.();
  unlistenExternalChange?.();
  disposed = true;
  unlistenHydrating?.();
  hydration.releaseEmbeds();
  hydration.close();
  if (updatedTimer) clearTimeout(updatedTimer);
});

/**
 * ADR-0016 §2: the editor saves patch sets through `save_patch`, debounced
 * 1s idle / on blur / on unmount, and on the save command — all internal to
 * `CodeMirrorEditor.vue`. This only reflects the outcome in the status
 * strip (§9.1: no modal on the write path; a refusal resolves in place).
 */
/** The save was refused outright; say exactly why and that nothing was written. */
function refusalMessage(error: unknown): string {
  if (isIpcError(error) && error.kind === "line_endings_would_fuse") {
    return `the save was refused because the note mixes line-ending styles at line ${error.line + 1}; nothing was written`;
  }
  return `the save was refused; nothing was written: ${saveErrorReason(error)}`;
}

/** A wikilink was followed: by click, or by Mod-Enter. */
function onFollowLink(link: FollowLinkTarget): void {
  if (link.path !== null) return void followTo(link.path, link.subpath);
  const note = parseLinkInner(link.target).note || link.target;
  store.setMark(
    link.failed
      ? "couldn't follow the link: the index didn't answer"
      : link.notesOnly
        ? "files can be followed once the index is ready"
        : `no note named \u201C${escapeUntrusted(note)}\u201D`,
  );
}

const NOT_OPENED_LINK = "couldn't open the link; copy its address from the note";

/** A Markdown link or an address was followed (#440; FR-EDT-02, NFR-SEC-01). Only the person's gesture comes
 * here; the note, its unsaved text and the focus are left alone. */
function onFollowAddress(written: string): void {
  const address = readAddress(written);
  if (address.kind === "web") {
    void openUrl(address.href).catch(() => store.setMark(NOT_OPENED_LINK));
    return;
  }
  // What cannot be read is refused in the same words as another scheme: nobody is told to copy it.
  store.setMark(address.kind === "path" ? "Markdown links to notes cannot be followed yet" : "Serat opens only web and email links");
}

/** The address of a focused web link, on the strip while it has the keyboard. */
let focusedLink: string | null = null;
function onLinkFocus(href: string | null): void {
  if (href === null) {
    if (focusedLink !== null && store.marksText === focusedLink) store.setMark("");
    focusedLink = null;
  } else store.setMark((focusedLink = focusedLine(href)));
}

function onDirtyChanged(dirty: boolean): void {
  if (!dirty) clearSaveFailure();
  editorDirty.value = dirty;
  if (dirty) bufferTouched += 1;
}

function showSaveFailure(text: string, system: string | null = null): void {
  saveFailure.value = { text, system };
}

function onSaveOutcome(outcome: SaveOutcome): void {
  switch (outcome.kind) {
    case "saved":
      store.setBaseHash(outcome.written.hash);
      clearSaveFailure();
      break;
    case "stale":
      if (isIpcError(outcome.error) && outcome.error.kind === "stale_hash") {
        // Only a buffer with unsaved edits saves, and reopening keeps such a buffer: the editor itself asks
        // for the difference, then merges it or puts the choice on the note.
        showSaveFailure("not saved: changed on disk since it was read — your text is kept; see the notice on the note");
        saveFailure.value!.changedOnDisk = true;
      } else {
        showSaveFailure(`not saved: ${saveErrorReason(outcome.error)}`);
      }
      break;
    case "refused":
    case "rejected":
      showSaveFailure(
        outcome.kind === "refused" ? refusalMessage(outcome.error) : `not saved: ${saveErrorReason(outcome.error)}`,
        saveSystemMessage(outcome.error),
      );
      saveFailureSaid.value = NOT_SAVED_SAID;
      break;
    case "noop":
    case "coalesced":
      break;
  }
}
</script>

<template>
  <header class="titlebar">
    <span class="wordmark">Serat</span>
    <span class="vault">{{ store.vaultRoot ?? "no vault" }}</span>
    <div class="pane-toggles">
      <button
        ref="treeToggle"
        type="button"
        class="tree-toggle"
        :class="{ 'pane-shut': shut.tree }"
        aria-controls="pane-tree"
        :aria-expanded="flyover === 'tree'"
        @click="onPaneButton('tree')"
        @keydown="onFlyoverKeydown('tree', $event)"
        @focusout="onToggleFocusout('tree', $event)"
      >
        Files
      </button>
      <button
        ref="contextToggle"
        type="button"
        class="context-toggle"
        :class="{ 'pane-shut': shut.context }"
        title="Backlinks and search results"
        aria-controls="pane-context"
        :aria-expanded="flyover === 'context'"
        @click="onPaneButton('context')"
        @keydown="onFlyoverKeydown('context', $event)"
        @focusout="onToggleFocusout('context', $event)"
      >
        Context
      </button>
    </div>
  </header>

  <main class="workspace" :class="{ 'tree-open': flyover === 'tree', 'context-open': flyover === 'context', 'tree-shut': shut.tree, 'context-shut': shut.context }">
    <aside id="pane-tree" ref="treePane" class="pane pane-tree" aria-label="File tree" @keydown="onFlyoverKeydown('tree', $event)" @focusout="keepFocused('tree', $event)">
      <FileTree
        ref="treeRef"
        :open-path="hydration.pane?.path ?? (editorDirty && store.openNote ? store.openNote : (viewing ?? store.openNote))"
        :open-dirty="editorDirty"
        :vault-id="store.vaultId"
        :vault-open="store.vaultOpen"
        :create-entry="createEntry"
        :bindings="treeMenuBindings"
        :insert-blocked="insertLinkBlocked"
        @open="onTreeOpen"
        @insert-link="onInsertLink"
        @rename="onTreeRename"
        @pending-listing="(p) => (pendingListing = p)"
        @removed="onTreeRemoved"
        @focus-document="focusDocument"
        @added="onTreeAdded"
      />
    </aside>
    <div class="editor-column" @focusin="hide()" @pointerdown="hide()">
      <div v-if="noVault" class="no-vault" data-testid="no-vault">
        <p>No vault open</p>
        <button type="button" data-testid="no-vault-open" @click="openVaultDialog()">Open vault…</button>
      </div>
      <OnlineOnlyPane
        v-if="hydration.pane"
        ref="onlineOnlyRef"
        :state="hydration.pane"
        @download="(p: string) => startDownload(p)"
        @cancel="hydration.cancel()"
      />
      <ViewerHost
        ref="viewerRef"
        v-if="viewing !== null && !hydration.pane"
        :path="viewing"
        :hit="viewerHit"
        @not-local="onViewerNotLocal"
        @download="downloadShown"
        @open-note="(p: string) => openNote(p)"
        @reveal="treeRef?.focusTree()"
      />
      <!-- The editor and, at its foot, what the note's type says of it (#370). -->
      <div v-show="viewing === null && !noVault && !hydration.pane" class="note-pane">
      <CodeMirrorEditor
        v-show="viewing === null && !noVault && !hydration.pane"
        ref="editorRef"
        :ipc="editorIpc"
        :vault-id="store.vaultId"
        :vault-open="store.vaultOpen"
        :live-preview="livePreview"
        :dark="theme.dark"
        :commands="commands"
        placeholder="No note open."
        @toggle-live-preview="toggleLivePreview"
        @plain-text="(state: { shown: boolean; opening: number }) => (plainText = state)"
        @save-outcome="onSaveOutcome"
        @save-lost="onSaveLost"
        @follow-link="onFollowLink"
        @external-link-click="onFollowAddress"
        @link-focus="onLinkFocus"
        :open-generation="openGeneration"
        @open-note="followTo"
        @dirty-changed="onDirtyChanged"
        @external-merged="onExternalMerged"
        @save-blocked="(b: boolean) => (saveBlocked = b)"
        @closing-started="onClosingStarted"
        @closing-cancelled="onClosingCancelled"
        @unsafe-changed="onUnsafeChanged"
        @buffer-touched="bufferTouched += 1"
      />
      <TypeWarningBar
        ref="warningsRef"
        :path="store.openNote"
        :vault-id="store.vaultId"
        :index-kind="store.indexState?.kind ?? null"
        :dirty="editorDirty"
        :base-hash="() => editorRef?.baseHash() ?? null"
        :base-moved="store.baseHash"
        :covered="viewing !== null || noVault || !!hydration.pane"
        :quiet="() => noteCover() === 'compare'"
        :after="firstPaintMarked"
        :view="() => editorRef?.getView() ?? null"
        @focus-editor="focusWhatIsOpen"
        @say="(message: string) => store.setMark(message)"
      />
      </div>
    </div>
    <aside
      id="pane-context"
      ref="contextPane"
      class="pane pane-context"
      aria-label="Context"
      @keydown="onFlyoverKeydown('context', $event)"
      @focusout="keepFocused('context', $event)"
    >
      <p v-if="pendingListing !== null" class="listing-note" role="status" data-testid="listing-note">Listing…</p>
      <SearchPanel
        ref="searchRef"
        v-if="searchOpen"
        :not-local="store.notLocal"
        :index-state="store.indexState"
        :behind="store.behind !== null"
        :unread-notes="store.unreadNotes"
        @show-unread-notes="(returnTo) => refusedRef?.open({ forNotes: true, returnTo })"
        @open="openFromPane"
        @close="closeSearch"
        @show-online-only="(returnTo) => notLocalRef?.open(returnTo)"
      />
      <BacklinksPane
        ref="backlinksRef"
        :path="store.openNote"
        :missing="openNoteMissing"
        :index-state="store.indexState"
        @open="openFromPane"
      />
    </aside>
  </main>

  <QuickSwitcher
    v-if="switcherOpen"
    :create-note="createNoteFromSwitcher"
    @open="onSwitcherOpen"
    @close="switcherOpen = false"
    @focus-document="focusWhatIsOpen"
  />
  <CommandPalette
    v-if="paletteOpen"
    :blocked="blockedByCover"
    :registry="commands"
    @run="onPaletteRun"
    @close="paletteOpen = false"
    @focus-document="focusWhatIsOpen"
  />

  <footer class="statusbar">
    <!-- title: hover (the full text when it is cut), then the developer timings, which are in no visible text and
         no live region (index-state-copy.md, "The strip when crowded"). aria-describedby is always set, so that
         the title is never read as the description (aria-description is ARIA 1.3 draft, WebKitGTK worst). -->
    <IndexUnavailable
      :message="store.indexState?.kind === 'unavailable' ? store.indexState.message : null"
      :failed="store.indexTryFailed"
      :trying="store.indexTry && !store.indexTry.left ? store.indexTry.from : null"
      :timings="[store.paintLine, store.usableLine]"
      @retry="(from) => store.retryIndex(from)"
      @focus-fallback="focusAfterRetry"
    />
    <!-- In the index state's place while it is behind (#423): "index: ready" would read as all is well. -->
    <SearchBehind
      :cause="store.behind"
      :unsaved="failureLines.length > 0 || saveBlocked || switchRefused !== null || waitShown !== null"
      :pending="waitShown !== null && lostSaves.length === 0 && failureLines.length === 0 && !saveBlocked"
      :state-text="store.indexStatusText"
      :timings="[store.paintLine, store.usableLine]"
      @focus-fallback="focusAfterRetry"
    />
    <span
      v-if="store.indexState?.kind !== 'unavailable' && store.behind === null"
      class="index"
      :title="indexTitle"
      aria-describedby="index-state-detail"
      data-testid="index-state"
      >{{ store.indexStatusText }}</span
    >
    <!-- hidden: still the description, and not read a second time when the page is read through. -->
    <span id="index-state-detail" hidden>{{ indexDescription }}</span>
    <!-- #157: one quiet fact beside the Rebuilding text; no number in the text, the count is in the description. -->
    <template v-if="store.indexCheckProblems !== null">
      <span
        class="index-check"
        :title="describeIndexCheckDetail(store.indexCheckProblems)"
        aria-describedby="index-check-detail"
        data-testid="index-check-problems"
        >{{ INDEX_CHECK_TEXT }}</span
      >
      <span id="index-check-detail" class="sr-only">{{ describeIndexCheckDetail(store.indexCheckProblems) }}</span>
    </template>
    <ExtractionNotice :status="store.extraction" @focus-fallback="focusAfterRefused" />
    <!-- One-shot snapshot on entering and on leaving the waiting state (index-state-copy.md: announced once). -->
    <span class="sr-only" role="status" aria-live="polite" data-testid="index-live">{{ store.indexAnnouncement }}</span>
    <span class="sr-only" role="status" aria-atomic="true" data-testid="behind-live">{{ store.behindSpeech.text }}</span>
    <span class="sr-only" role="status" aria-atomic="true" data-testid="theme-live">{{ themeAnnouncement }}</span>
    <RefusedNames
      ref="refusedRef"
      :count="store.refusedNames"
      :notes="store.unreadNotes"
      :search-off="store.indexState?.kind === 'unavailable'"
      :vault-id="store.vaultId"
      @open-note="openUnreadNote"
      @focus-fallback="focusAfterRefused"
      @focus-document="focusWhatIsOpen"
    />
    <NotLocalFiles
      ref="notLocalRef"
      :count="store.notLocal"
      @open="openListed"
      @focus-fallback="focusAfterRefused"
      @focus-document="focusWhatIsOpen"
    />
    <SettingsNotice :problems="settingsProblems" @focus-fallback="focusAfterRefused" />
    <!-- Gone while the pane shows something else (a viewer, or the online-only pane). -->
    <PlainTextNote :shown="plainText.shown && !viewing && !hydration.pane" :opening="plainText.opening" />
    <span v-if="updatedExternally" class="updated-externally" data-testid="updated-externally">Updated externally</span>
    <span v-if="saveBlocked" class="save-blocked" data-testid="save-blocked">
      Not saved — file changed on disk
      <button type="button" class="blocked-compare strip-button" data-testid="blocked-compare" @click="editorRef?.compareWithDisk()">Compare</button>
    </span>
    <span class="marks" :title="store.marksText">{{ store.marksText }}</span>
    <span class="switch-said" role="status" data-testid="switch-status">{{ switchSaid }}</span>
    <span class="sr-only" role="status" data-testid="wait-said">{{ lineSaid }}</span>
    <SaveFailureNotice
      :lost="lostSaves"
      :failures="failureLines"
      :system="saveFailure?.system"
      :refused="switchRefused"
      :waiting="waitShown"
      @stay="onStay"
      @dismiss="dismissLostSaves"
      @focus-editor="focusWhatIsOpen"
    />
    <!-- Always mounted: a save failure is spoken once, however often it is retried. -->
    <span class="sr-only" role="status" aria-atomic="true" data-testid="save-failure-live">{{ saveFailureSaid }}</span>
    <span class="sr-only" role="status" aria-atomic="true" data-testid="save-lost-live">{{ lostSaveSaid }}</span>
    <button
      type="button"
      class="theme-switch strip-button"
      :title="themeName"
      :aria-label="themeName"
      data-testid="theme-switch"
      @click="cycleTheme()"
    >
      Theme: {{ THEME_LABELS[theme.mode] }}<span v-if="themeResolved" class="theme-resolved"> ({{ themeResolved }})</span>
    </button>
  </footer>
</template>
