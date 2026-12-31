<!--
  Backlinks pane (backlinks-pane.md; FR-NAV-04, US-03; architecture.md §4.5 R2).
  One entry per distinct (source note, source block), grouped by source note
  for display only. Excerpts are plain text nodes (never innerHTML). The
  read is made when the open note changes and when `index://changed`
  invalidates it; never per keystroke. A not-`Ready` index is stated, not
  papered over. Every save brings that event, so an answer equal to the shown
  one changes nothing, events during a read ask for one more read and no
  more, and only the groups that differ are drawn again (#374, NFR-PRF-02).
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";

import { paneLine } from "@/index/indexText";
import { defaultPaneIpc, type PaneIpcAdapter } from "@/ipc/paneAdapter";
import type { Backlink } from "@/ipc/generated/Backlink";
import type { BlockLocation } from "@/ipc/generated/BlockLocation";
import type { IndexState } from "@/ipc/generated/IndexState";
import { splitSnippet, titleOf } from "@/panes/text";

const props = withDefaults(
  defineProps<{
    /** Vault-relative path of the note whose backlinks to show, or null. */
    path: string | null;
    ipc?: PaneIpcAdapter;
    /** Shown instead of the list when the open note was deleted. */
    missing?: boolean;
    /** Skeleton rows are held at least this long so a fast answer does not flash. */
    minLoadingMs?: number;
    /** The index as it is now (#394); `null` = nothing heard of it. */
    indexState?: IndexState | null;
  }>(),
  { ipc: () => defaultPaneIpc, missing: false, minLoadingMs: 100, indexState: null },
);

const emit = defineEmits<{
  // `newTab` is carried for the contract's sake; there are no tabs in P1, so hosts ignore it.
  open: [payload: { path: string; block: BlockLocation | null; newTab: boolean }];
}>();

interface Group {
  source: string;
  title: string;
  entries: Backlink[];
  /** Everything the group draws and opens: equal means nothing to draw again. */
  sig: string;
}

type PaneState =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "ready"; groups: Group[]; count: number }
  | { kind: "empty" }
  | { kind: "not-ready"; state: IndexState }
  | { kind: "error" };

const state = shallowRef<PaneState>({ kind: "idle" });
const focusedIndex = ref(0);
let token = 0;
/** A read for the current path is under way, and whether the index changed since it was asked. */
let reading = false;
let changedMeanwhile = false;
let disposed = false;
let unlisten: (() => void) | null = null;
/** The path the shown state belongs to; a re-read of the same path swaps in place (no skeleton). */
let shownPath: string | null = null;
const root = ref<HTMLElement | null>(null);
/**
 * Roving tabindex: the section is the tab stop until an entry holds focus; then
 * the focused entry is (tabindex -1, focused programmatically) and the section
 * steps out of the tab order. The destination flash on navigate is the editor's
 * (backlinks-pane.md: "the one flash-on-navigate"), not this pane's.
 */
const roving = ref(false);

/** "frontmatter: owner, reviewers" (keys in the order the read returns them); the bare word when the
 * keys are absent or empty (a body link, an older index, an unattributable key: degraded, not an error). */
function frontmatterLabel(entry: Backlink): string {
  const keys = entry.frontmatter_keys;
  return Array.isArray(keys) && keys.length > 0 ? `frontmatter: ${keys.join(", ")}` : "frontmatter";
}

function group(items: Backlink[], shown: Group[]): Group[] {
  const bySource = new Map<string, Backlink[]>();
  for (const item of items) {
    const entries = bySource.get(item.source_path);
    if (entries) entries.push(item);
    else bySource.set(item.source_path, [item]);
  }
  const old = new Map(shown.map((g) => [g.source, g]));
  return [...bySource].map(([source, entries]) => {
    const sig = JSON.stringify(entries);
    const same = old.get(source);
    // The shown object is kept, so that what did not change is not drawn again.
    return same?.sig === sig ? same : { source, title: titleOf(source, entries[0].source_title), entries, sig };
  });
}

/** Every entry in the order shown, and each one's place in it. */
const flat = computed(() => (state.value.kind === "ready" ? state.value.groups.flatMap((g) => g.entries) : []));
const places = computed(() => new Map(flat.value.map((entry, index) => [entry, index])));

/** Which entry of `g` is the current one, or -1: what a group's drawing depends on besides the group. */
function currentIn(g: Group): number {
  const at = focusedIndex.value - (places.value.get(g.entries[0]) ?? 0);
  return at >= 0 && at < g.entries.length ? at : -1;
}

const keyOf = (entry: Backlink): string => `${entry.source_path}\n${entry.block ? entry.block.block_id : "fm"}`;

/** Puts an answer for the shown path on screen. An equal one changes nothing: no state, no focus. */
function show(next: PaneState): void {
  const now = state.value;
  if (now.kind === "empty" && next.kind === "empty") return;
  if (now.kind === "not-ready" && next.kind === "not-ready" && JSON.stringify(now.state) === JSON.stringify(next.state)) return;
  if (now.kind === "ready" && next.kind === "ready" && now.groups.length === next.groups.length) {
    if (next.groups.every((g, i) => g === now.groups[i])) return;
  }
  const current = flat.value[focusedIndex.value];
  const held = root.value !== null && root.value !== document.activeElement && root.value.contains(document.activeElement);
  state.value = next;
  const found = current ? flat.value.findIndex((entry) => keyOf(entry) === keyOf(current)) : -1;
  focusedIndex.value = found >= 0 ? found : Math.min(focusedIndex.value, Math.max(0, flat.value.length - 1));
  if (!held) return;
  // A row that was removed or moved has lost focus: it goes back to the current entry.
  void nextTick(() => {
    if (root.value?.contains(document.activeElement)) return;
    if (flat.value.length > 0) moveTo(focusedIndex.value);
    else root.value?.focus();
  });
}

/**
 * `background`: an `index://changed` re-read of the note already shown. The old
 * answer stays on screen until a differing one lands; the skeleton is for a
 * path change only.
 */
async function load(background = false): Promise<void> {
  const mine = ++token;
  const path = props.path;
  reading = false;
  changedMeanwhile = false;
  if (!path || props.missing) {
    shownPath = null;
    state.value = { kind: "idle" };
    return;
  }
  const keep = background && shownPath === path && state.value.kind !== "idle" && state.value.kind !== "loading";
  if (!keep) {
    state.value = { kind: "loading" };
    focusedIndex.value = 0;
  }
  shownPath = path;
  reading = true;
  const floor = keep ? Promise.resolve() : new Promise<void>((resolve) => setTimeout(resolve, props.minLoadingMs));
  let result = null;
  try {
    [result] = await Promise.all([props.ipc.backlinks({ path }), floor]);
  } catch {
    if (mine === token && !keep) state.value = { kind: "error" };
  }
  if (mine !== token) return; // a newer load superseded this one
  reading = false;
  if (result?.kind === "not_ready") {
    show({ kind: "not-ready", state: result.state });
  } else if (result?.value.length === 0) {
    show({ kind: "empty" });
  } else if (result) {
    const shown = state.value.kind === "ready" ? state.value.groups : [];
    show({ kind: "ready", groups: group(result.value, shown), count: result.value.length });
  }
  if (changedMeanwhile) void load(true);
}

/** `index://changed`: at most one read runs and one waits, however many events arrive. */
function onChanged(): void {
  if (reading) changedMeanwhile = true;
  else void load(true);
}

watch(() => [props.path, props.missing], () => void load());

const BUILDING = "Building the index — backlinks available shortly.";
const offLine = computed(() => paneLine(props.indexState, "Backlinks are off. See the status bar.", BUILDING));
// Focus is not lost with a list (#394): a focused entry that gives way to the line leaves it to the pane, where
// ⌘3 puts it. Asked before the page is redrawn.
watch(offLine, (line) => {
  const at = document.activeElement;
  if (line === null || !at || at === root.value || !root.value?.contains(at)) return;
  roving.value = false; // the pane is the tab stop again
  void nextTick(() => root.value?.focus());
});
// Ready again: the list is read again, with no key, press or edit.
watch(
  () => props.indexState?.kind,
  (kind, was) => {
    if (kind === "ready" && was !== undefined) void load(state.value.kind === "ready" || state.value.kind === "empty");
  },
);

onMounted(() => {
  void load();
  props.ipc
    .onIndexChanged(onChanged)
    .then((off) => {
      if (disposed) off(); // resolved after unmount: do not leak the listener
      else unlisten = off;
    })
    .catch(() => undefined);
});
onBeforeUnmount(() => {
  disposed = true;
  token += 1;
  unlisten?.();
});

function openEntry(entry: Backlink, newTab: boolean): void {
  emit("open", { path: entry.source_path, block: entry.block, newTab });
}

function onKeydown(event: KeyboardEvent): void {
  const entries = flat.value;
  if (entries.length === 0 || offLine.value !== null) return; // no key opens what is not shown
  if (event.key === "ArrowDown") {
    moveTo(Math.min(entries.length - 1, focusedIndex.value + 1));
  } else if (event.key === "ArrowUp") {
    moveTo(Math.max(0, focusedIndex.value - 1));
  } else if (event.key === "Enter") {
    openEntry(entries[focusedIndex.value], event.ctrlKey || event.metaKey);
  } else {
    return;
  }
  event.preventDefault();
}

/** Moves the selection and DOM focus together. */
function moveTo(index: number): void {
  focusedIndex.value = index;
  roving.value = true;
  void nextTick(() => root.value?.querySelectorAll<HTMLElement>(".serat-backlink")[index]?.focus());
}

/** Tabbing (or ⌘3) onto the section lands on the current entry. */
function onSectionFocus(event: FocusEvent): void {
  if (event.target === root.value && offLine.value === null && flat.value.length > 0) moveTo(focusedIndex.value);
}

function onFocusOut(event: FocusEvent): void {
  if (!root.value?.contains(event.relatedTarget as Node | null)) roving.value = false;
}

function onEntryClick(entry: Backlink): void {
  moveTo(places.value.get(entry) ?? 0);
  openEntry(entry, false);
}

function focus(): void {
  root.value?.focus();
}
defineExpose({ focus });

const total = (): number => (state.value.kind === "ready" ? state.value.count : 0);
</script>

<template>
  <section
    ref="root"
    class="serat-backlinks"
    aria-label="Backlinks"
    data-testid="backlinks"
    :tabindex="roving ? -1 : 0"
    @keydown="onKeydown"
    @focus="onSectionFocus"
    @focusout="onFocusOut"
  >
    <h3>Backlinks<span v-if="state.kind === 'ready' && !offLine"> ({{ total() }})</span></h3>
    <p v-if="missing" class="serat-backlinks-note">This note no longer exists</p>
    <p v-else-if="path && offLine" class="serat-backlinks-note" data-testid="backlinks-off">{{ offLine }}</p>
    <div v-else-if="state.kind === 'loading'" class="serat-backlinks-skeleton" data-testid="backlinks-loading" aria-hidden="true">
      <div class="serat-skeleton-row"></div>
      <div class="serat-skeleton-row"></div>
    </div>
    <p v-else-if="state.kind === 'empty'" class="serat-backlinks-note">Nothing links here yet.</p>
    <p v-else-if="state.kind === 'not-ready'" class="serat-backlinks-note" data-testid="backlinks-not-ready">
      Building the index — backlinks available shortly.
    </p>
    <p v-else-if="state.kind === 'error'" class="serat-backlinks-note">Backlinks could not be read.</p>
    <!-- One group per source note; the title labels the group and is never a bare child of a list. -->
    <div v-else-if="state.kind === 'ready'" role="list">
      <div
        v-for="g in state.groups"
        :key="g.source"
        v-memo="[g, currentIn(g)]"
        role="listitem"
        class="serat-backlinks-group"
      >
        <div class="serat-backlinks-source" role="presentation">{{ g.title }}</div>
        <div role="list" :aria-label="g.title">
          <div
            v-for="(entry, i) in g.entries"
            :key="(entry.block ? entry.block.block_id : 'fm') + ':' + i"
            role="listitem"
            class="serat-backlink"
            tabindex="-1"
            :class="{ 'serat-backlink-focused': i === currentIn(g) }"
            :aria-label="g.title + ': ' + (entry.block ? entry.excerpt : frontmatterLabel(entry))"
            @click="onEntryClick(entry)"
          >
            <span v-if="!entry.block" class="serat-backlink-frontmatter">{{ frontmatterLabel(entry) }}</span>
            <span v-else class="serat-backlink-excerpt"
              ><template v-for="(seg, k) in splitSnippet(entry.excerpt)" :key="k">{{ seg.text }}</template></span
            >
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.serat-backlinks {
  outline: none;
  padding: 0.5rem;
}
/* Rows out of sight are not laid out or painted; they stay in the reading order and can take focus.
   The padding keeps a row's focus ring inside the group's paint box. */
.serat-backlinks-group {
  content-visibility: auto;
  contain-intrinsic-size: auto 60px;
  margin: 0 -4px;
  padding: 0 4px;
}
.serat-backlink {
  cursor: pointer;
  padding: 4px 6px;
  font-family: Georgia, serif;
  font-size: 13px;
}
.serat-backlink-focused {
  background: var(--serat-surface-selected);
}
.serat-backlink-frontmatter {
  font-family: ui-monospace, monospace;
  font-size: 11px;
  color: var(--serat-text-secondary);
}
.serat-backlinks-source {
  margin: 0.5rem 0 0;
  font-size: 12px;
  color: var(--serat-text-secondary);
}
.serat-skeleton-row {
  height: 32px;
  margin: 4px 0;
  opacity: 0.4;
  background: currentColor;
}
.serat-backlinks-note {
  color: var(--serat-text-secondary);
}
</style>
