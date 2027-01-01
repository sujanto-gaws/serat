<!--
  The "N files online only" strip fact and its paged list (ADR-0018 item 11 and Amendment 1; FR-VLT-12,
  US-43, NFR-USE-01). Same pattern as the refused-names panel. The list is something to read, not a queue:
  its only action opens one row's file, and nothing here calls `hydrate`. Paths are untrusted text.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import { notLocalList } from "@/ipc/client";
import type { IndexRead } from "@/ipc/generated/IndexRead";
import type { NotLocalList } from "@/ipc/generated/NotLocalList";
import type { NotLocalListArgs } from "@/ipc/generated/NotLocalListArgs";
import { ANNOUNCE_DEBOUNCE_MS, escapeUntrusted, REFETCH_DEBOUNCE_MS } from "@/refused/refusedText";
import { returnAfterPress, returnFocus, returnFromPanel } from "@/overlays/returnFocus";
import CloudGlyph from "./CloudGlyph.vue";
import { formatBytes, notLocalCountText } from "./notLocalText";
import { usePanelPlacement } from "@/strip/panelPlacement";

const props = withDefaults(
  defineProps<{
    /** `IndexStatus.not_local`; `null` = absent (not counting). */
    count: number | null;
    /** The `not_local_list` command; injectable for tests. */
    load?: (args: NotLocalListArgs) => Promise<IndexRead<NotLocalList>>;
  }>(),
  { load: (args: NotLocalListArgs) => notLocalList(args) },
);

const emit = defineEmits<{
  open: [path: string, size: number];
  "focus-fallback": [];
  /** Focus cannot go back where it came from: the host has the editor's own `focus()`. */
  "focus-document": [];
}>();

/** `NOT_LOCAL_LIST_MAX` in contracts/ipc.rs: one page. */
const PAGE = 500;

const open = ref(false);
const page = ref<NotLocalList | null>(null);
const offset = ref(0);
const problem = ref<"" | "failed" | "not-ready">("");
const root = ref<HTMLElement | null>(null);
const button = ref<HTMLButtonElement | null>(null);
const dialog = ref<HTMLElement | null>(null);
usePanelPlacement(() => open.value, button, dialog);

const text = computed(() => notLocalCountText(props.count));
// The button that goes while it has the focus would leave it on <body>. Asked before the page is redrawn.
watch(text, (now) => {
  if (now === null && button.value && document.activeElement === button.value) void nextTick(() => emit("focus-fallback"));
});
const announced = ref<number | null>(props.count);
let announceTimer: ReturnType<typeof setTimeout> | null = null;
let refetchTimer: ReturnType<typeof setTimeout> | null = null;
let fetchSeq = 0;
/** A request is out. Another asked for meanwhile is made when it has answered, never instead of it, or slow
 * answers under a changing count would show nothing at all. */
let loading = false;
let again = false;
/** The page last asked for, which a later request is for. */
let asked = 0;

const sentence = computed(() => {
  const n = page.value?.total ?? 0;
  if (n === 0) return "No online-only files to show.";
  const what = n === 1 ? "1 file in your vault is" : `${n} files in your vault are`;
  return `${what} stored online only. Serat downloads one only when you open it.`;
});
const range = computed(() => {
  const p = page.value;
  if (!p || p.total <= PAGE) return "";
  return `Showing ${offset.value + 1}–${offset.value + p.entries.length} of ${p.total}`;
});

async function fetchPage(at: number): Promise<void> {
  asked = at;
  if (loading) {
    again = true;
    return;
  }
  const seq = fetchSeq;
  loading = true;
  do {
    again = false;
    await ask(seq);
  } while (seq === fetchSeq && again && open.value);
  if (seq === fetchSeq) loading = false;
}

/** Drops what is on its way. */
function drop(): void {
  fetchSeq += 1;
  loading = again = false;
}

async function ask(seq: number): Promise<void> {
  let at = asked;
  const hadFocus = !!dialog.value?.contains(document.activeElement);
  try {
    let read = await props.load({ offset: at, limit: PAGE });
    // The list shrank under this page: show the last page that exists.
    if (read.kind === "ready" && at > 0 && read.value.entries.length === 0) {
      if (seq !== fetchSeq) return;
      const last = Math.max(0, Math.floor((read.value.total - 1) / PAGE) * PAGE);
      if (asked === at) asked = last;
      at = last;
      read = await props.load({ offset: at, limit: PAGE });
    }
    if (seq !== fetchSeq) return;
    if (read.kind === "not_ready") problem.value = "not-ready";
    else {
      problem.value = "";
      offset.value = at;
      page.value = read.value;
    }
  } catch {
    if (seq !== fetchSeq) return;
    problem.value = "failed";
  }
  await nextTick();
  // A page button or Retry that unmounted must not drop focus to <body>.
  // A button that has just been disabled (`Next` on the last page) holds the focus no longer.
  const lost = !dialog.value?.contains(document.activeElement) || !!document.activeElement?.matches(":disabled");
  if (open.value && hadFocus && lost) dialog.value?.focus();
}

/** Set when something other than the strip or the palette opened the list: what takes focus back. It answers
 * `null` once its own surface has gone, and focus then goes where it does for the strip. */
let returnTo: (() => HTMLElement | null) | null = null;
/** Where focus was when the list was opened without one: the strip button, or wherever the palette was
 * opened from. */
let opener: HTMLElement | null = null;

async function openPanel(from: (() => HTMLElement | null) | null = null): Promise<void> {
  returnTo = from;
  if (open.value) return void dialog.value?.focus();
  opener = document.activeElement === document.body ? null : (document.activeElement as HTMLElement | null);
  page.value = null;
  offset.value = 0;
  problem.value = "";
  open.value = true;
  drop();
  void fetchPage(0);
  await nextTick();
  dialog.value?.focus();
}

function closePanel(restore: boolean): void {
  if (!open.value) return;
  open.value = false;
  drop();
  if (refetchTimer) clearTimeout(refetchTimer);
  refetchTimer = null;
  if (!restore) return;
  // Asked after the tick: what opened the list may be going in the same update.
  void nextTick(giveBack);
}

/** Returns the focus to where the list was opened from. */
function giveBack(): void {
  const origin = opener;
  opener = null;
  if (!returnTo && returnFromPanel(origin, () => emit("focus-document"))) return;
  const target = returnTo?.() ?? button.value;
  if (!target) emit("focus-fallback");
  // It may be in a pane that has closed since: what takes no focus leaves it to the document (#418).
  else if (!returnFocus(target)) emit("focus-document");
}

function toggle(): void {
  // A press does not focus a button in every browser, and the button is what the list returns to.
  button.value?.focus();
  if (open.value) {
    returnTo = opener = null; // closed from the strip button: focus stays on it
    closePanel(true);
  } else void openPanel();
}

function openRow(path: string, size: number): void {
  closePanel(false);
  emit("open", path, size);
}

watch(
  () => props.count,
  (next) => {
    if (announceTimer) clearTimeout(announceTimer);
    announceTimer = setTimeout(() => (announced.value = next), ANNOUNCE_DEBOUNCE_MS);
    if (!open.value) return;
    if (next === null) return closePanel(true);
    if (refetchTimer) clearTimeout(refetchTimer);
    refetchTimer = setTimeout(() => void fetchPage(asked), REFETCH_DEBOUNCE_MS);
  },
);

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  closePanel(true);
}
function onFocusout(event: FocusEvent): void {
  const next = event.relatedTarget as Node | null;
  if (open.value && next && !root.value?.contains(next)) closePanel(false);
}
function onPointerDown(event: Event): void {
  if (!open.value || root.value?.contains(event.target as Node)) return;
  const hadFocus = !!root.value?.contains(document.activeElement);
  closePanel(false);
  if (hadFocus) returnAfterPress(opener, giveBack, () => emit("focus-document"));
}
document.addEventListener("pointerdown", onPointerDown, true);
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", onPointerDown, true);
  if (announceTimer) clearTimeout(announceTimer);
  if (refetchTimer) clearTimeout(refetchTimer);
});

defineExpose({ open: openPanel, close: () => closePanel(false) });
</script>

<template>
  <span ref="root" class="not-local" @focusout="onFocusout">
    <span role="status" aria-live="polite" aria-atomic="true" class="sr-only" data-testid="not-local-status">{{
      notLocalCountText(announced) ?? ""
    }}</span>
    <button
      v-if="text !== null"
      ref="button"
      type="button"
      class="not-local-count strip-button"
      data-testid="not-local-count"
      aria-haspopup="dialog"
      :aria-expanded="open"
      @click="toggle"
    >
      <CloudGlyph /> {{ text }}
    </button>
    <div
      v-if="open"
      ref="dialog"
      class="not-local-panel strip-panel"
      role="dialog"
      aria-modal="false"
      aria-labelledby="not-local-title"
      tabindex="-1"
      data-testid="not-local-panel"
      @keydown="onKeydown"
    >
      <div class="not-local-head">
        <h2 id="not-local-title">Files online only</h2>
        <button type="button" class="not-local-close" aria-label="Close" data-testid="not-local-close" @click="closePanel(true)">&times;</button>
      </div>
      <p v-if="problem === 'not-ready'" class="not-local-secondary" role="status" data-testid="not-local-not-ready">
        The list is available when the index is ready.
      </p>
      <p v-else-if="problem === 'failed'" class="not-local-secondary" role="status" data-testid="not-local-failed">
        Couldn't load the list.
      </p>
      <button v-if="problem" type="button" class="not-local-button" data-testid="not-local-retry" @click="fetchPage(offset)">Retry</button>
      <template v-if="page">
        <p class="not-local-secondary" data-testid="not-local-sentence">{{ sentence }}</p>
        <ul v-if="page.entries.length > 0" role="list" tabindex="0" aria-label="Files online only" class="not-local-rows">
          <li v-for="entry in page.entries" :key="entry.path" class="not-local-row">
            <span class="not-local-path" data-testid="not-local-path">{{ escapeUntrusted(entry.path) }}</span>
            <span class="not-local-secondary">{{ formatBytes(entry.size) }}</span>
            <button
              type="button"
              class="not-local-button"
              data-testid="not-local-open"
              :aria-label="`Open ${escapeUntrusted(entry.path)}`"
              @click="openRow(entry.path, entry.size)"
            >
              Open
            </button>
          </li>
        </ul>
        <div v-if="range" class="not-local-pager">
          <button type="button" class="not-local-button" data-testid="not-local-prev" :disabled="offset === 0" @click="fetchPage(offset - PAGE)">Previous</button>
          <span class="not-local-secondary" data-testid="not-local-range">{{ range }}</span>
          <button
            type="button"
            class="not-local-button"
            data-testid="not-local-next"
            :disabled="offset + page.entries.length >= page.total"
            @click="fetchPage(offset + PAGE)"
          >
            Next
          </button>
        </div>
      </template>
    </div>
  </span>
</template>

<style scoped>
.not-local-count {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: 0;
  background: none;
  padding: 0;
  font: inherit;
  color: var(--serat-text-secondary);
  cursor: pointer;
}
.not-local-count:hover,
.not-local-count:focus-visible {
  color: var(--serat-text-primary);
  text-decoration: underline;
}
.not-local-panel {
  width: min(440px, 90vw);
  --panel-cap: 50vh;
  display: flex;
  flex-direction: column;
  padding: 10px 12px;
  background: var(--serat-surface-overlay);
  color: var(--serat-text-primary);
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-md);
  box-shadow: var(--serat-elevation-overlay);
}
.not-local-head,
.not-local-pager {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
.not-local-head h2 {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
}
.not-local-close {
  width: 24px;
  height: 24px;
  border: 0;
  background: none;
  font-size: 18px;
  line-height: 1;
  color: inherit;
  cursor: pointer;
}
.not-local-secondary {
  margin: 6px 0;
  color: var(--serat-text-secondary);
}
.not-local-rows {
  list-style: none;
  margin: 0;
  padding: 0;
  overflow-y: auto;
}
.not-local-row {
  display: flex;
  align-items: baseline; /* size and button stay level with the path's first line, however far it wraps */
  gap: 8px;
  padding: 4px 0;
  border-top: 1px solid var(--serat-border-hairline);
  content-visibility: auto;
}
.not-local-path {
  flex: 1;
  min-width: 0;
  font-family: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
  overflow-wrap: anywhere;
}
/* the size stays on one line; the path takes the wrapping */
.not-local-row .not-local-secondary {
  flex-shrink: 0;
  margin: 0;
  white-space: nowrap;
}
.not-local-row .not-local-button {
  align-self: baseline;
}
.not-local-button {
  align-self: flex-start;
  min-height: 24px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
}
.not-local-button:disabled {
  color: var(--serat-text-tertiary);
  cursor: default;
}
@media (max-width: 719px) {
  .not-local-panel {
    --panel-cap: 60vh;
  }
}
/* A short window has one scroller, the panel: the list is as tall as its rows, and the heading row, with Close,
   stays on top (components.md, "The two list panels in a short window"; #407). The panel's top padding moves
   into the heading, so nothing can show above it. */
@media (max-height: 520px) {
  .not-local-panel {
    padding-top: 0;
    scroll-padding-top: 38px; /* the heading row (34px) and 4px more, for the focus ring of what is scrolled to */
  }
  .not-local-head {
    position: sticky;
    top: 0;
    z-index: 1;
    flex-shrink: 0;
    box-sizing: border-box;
    height: 34px;
    padding-top: 10px;
    margin-inline: -12px; /* over the panel's side padding, or a focused list's ring shows beside the row */
    padding-inline: 12px;
    background: var(--serat-surface-overlay);
  }
  .not-local-rows {
    flex-shrink: 0;
    overflow: visible;
  }
}
</style>
