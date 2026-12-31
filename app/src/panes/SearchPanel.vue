<!--
  Search panel (search-panel.md; FR-NAV-02 P1 half, US-05; architecture.md §4.5).
  - Runs on Enter and after 250 ms of idle typing; nothing is sent while typing.
  - An unbalanced quote or a second `[key:value]` is refused here, before any
    IPC call, with a message; the characters are never swallowed.
  - A not-`Ready` index replaces the results entirely ("Building the index"),
    and the pending query re-runs when the index changes.
  - Snippets are split on the match delimiters into text nodes; never innerHTML.
  - A hit in a sidecar or in a binary's extracted text says where it is (FR-NAV-08, FR-BIN-06).
  - The results of a search that ran say how many online-only files it did not look inside
    (unread-notes.md, *Search and online-only files*; US-05, FR-VLT-12), and before that how many notes
    Serat could not read (*In the search panel*; #402, FR-NAV-02).
-->
<script setup lang="ts">
import { BEHIND_IN_SEARCH } from "@/index/indexText";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

import { paneLine } from "@/index/indexText";
import { defaultPaneIpc, type PaneIpcAdapter } from "@/ipc/paneAdapter";
import type { BlockLocation } from "@/ipc/generated/BlockLocation";
import type { IndexState } from "@/ipc/generated/IndexState";
import type { SearchHit } from "@/ipc/generated/SearchHit";
import { APPROXIMATE_FILE, assetHitOf, blockOf, mayHaveChanged, placeParts, type AssetHit, type PlacePart } from "@/panes/hitPlace";
import { CASE_SENSITIVE_HINT, checkQuery, SECOND_FILTER_MESSAGE, UNBALANCED_QUOTE_MESSAGE } from "@/panes/searchQuery";
import { folderOf, plainSnippet, splitSnippet, titleOf } from "@/panes/text";
import { escapeProse, escapeUntrusted } from "@/refused/refusedText";
import { extensionOf } from "@/viewers/assetKind";

const PAGE = 50;

/** The `[key:value]` filter in a query, for labelling results of a continued page. */
function filterOf(query: string): string | null {
  const c = checkQuery(query);
  return c.kind === "ok" ? c.filter : null;
}

const props = withDefaults(
  defineProps<{
    ipc?: PaneIpcAdapter;
    /** Idle time before a search runs without Enter (§4.5: 250 ms). */
    settleMs?: number;
    /** A wait longer than this shows skeleton rows. */
    skeletonAfterMs?: number;
    /** `IndexStatus.not_local`; `null` = absent (not counting, and on Linux). */
    notLocal?: number | null;
    /** The index as it is now (#394); `null` = nothing heard of it. */
    indexState?: IndexState | null;
    /** `IndexStatus.unread_notes`; `null` = not counted. */
    unreadNotes?: number | null;
    /** `IndexStatus.behind` is present (#423): results may miss the newest changes. */
    behind?: boolean;
  }>(),
  { ipc: () => defaultPaneIpc, settleMs: 250, skeletonAfterMs: 150, notLocal: null, indexState: null, unreadNotes: null, behind: false },
);

const emit = defineEmits<{
  // `newTab` is carried for the contract's sake; there are no tabs in P1, so hosts ignore it.
  open: [payload: { path: string; block: BlockLocation | null; asset: AssetHit | null; newTab: boolean }];
  close: [];
  /** Asks the host for the online-only list. `returnTo` answers, when the list closes, with what in this panel
   * takes focus back; `null` once the panel has gone. */
  "show-online-only": [returnTo: () => HTMLElement | null];
  /** The same for the panel of notes Serat could not read. */
  "show-unread-notes": [returnTo: () => HTMLElement | null];
}>();

type View =
  | { kind: "idle" }
  | { kind: "waiting" }
  /** `ran` is false when the backend refused the query or found nothing to search for. */
  | { kind: "results"; query: string; filter: string | null; ran: boolean }
  | { kind: "not-ready" }
  | { kind: "error" };

const input = ref("");
const view = ref<View>({ kind: "idle" });
const hits = ref<SearchHit[]>([]);
const hasMore = ref(false);
const showSkeleton = ref(false);
const recent = ref<string[]>([]);
const focusedIndex = ref(0);
/** The query waiting for the index to become `Ready`. */
let pendingQuery: string | null = null;
/** `index://changed` arrived since the last run of the query was started. */
let changedMeanwhile = false;
let settleTimer: ReturnType<typeof setTimeout> | null = null;
let skeletonTimer: ReturnType<typeof setTimeout> | null = null;
let seq = 0;
let unlisten: (() => void) | null = null;
let disposed = false;
const inputEl = ref<HTMLInputElement | null>(null);

const check = computed(() => checkQuery(input.value));
const filterChip = computed(() => (check.value.kind === "ok" ? check.value.filter : null));
const refusal = computed(() => {
  const c = check.value;
  if (c.kind === "unbalanced_quote") return UNBALANCED_QUOTE_MESSAGE;
  if (c.kind === "second_filter") return SECOND_FILTER_MESSAGE(c.first);
  return null;
});

function clearTimers(): void {
  if (settleTimer) clearTimeout(settleTimer);
  if (skeletonTimer) clearTimeout(skeletonTimer);
  settleTimer = null;
  skeletonTimer = null;
}

/** Typing only schedules; the call is made 250 ms after the last keystroke. */
watch(input, () => {
  if (settleTimer) clearTimeout(settleTimer);
  // Setting the input from code that already ran this query (a recent search)
  // must not schedule it a second time.
  if (input.value.trim() === lastQuery) return;
  settleTimer = setTimeout(() => void run(false), props.settleMs);
});
let lastQuery: string | null = null;

async function run(more: boolean): Promise<void> {
  if (settleTimer) {
    clearTimeout(settleTimer);
    settleTimer = null;
  }
  // "Load more" continues the query that produced the shown results (`lastQuery`), never
  // whatever has since been typed into the box.
  if (more && lastQuery === null) return;
  const c = more ? ({ kind: "ok", filter: filterOf(lastQuery as string) } as const) : check.value;
  if (c.kind === "empty") {
    seq += 1;
    view.value = { kind: "idle" };
    hits.value = [];
    hasMore.value = false;
    return;
  }
  if (c.kind !== "ok") return; // refused before sending; the message is already showing
  const query = more ? (lastQuery as string) : input.value.trim();
  if (!more) {
    lastQuery = query;
    pendingQuery = null; // this is the run it waited for: `index://changed` must not start a second
    changedMeanwhile = false;
  }
  const mine = ++seq;
  const offset = more ? hits.value.length : 0;
  if (!more) {
    skeletonTimer = setTimeout(() => {
      if (mine === seq) showSkeleton.value = true;
    }, props.skeletonAfterMs);
    view.value = { kind: "waiting" };
  }
  let outcome;
  try {
    outcome = await props.ipc.search({ query, offset, limit: PAGE });
  } catch {
    if (mine === seq) view.value = { kind: "error" };
    return;
  } finally {
    if (skeletonTimer) clearTimeout(skeletonTimer);
    skeletonTimer = null;
    showSkeleton.value = false;
  }
  if (mine !== seq) return; // a newer query won
  if (outcome.kind === "not_ready") {
    // No partial results are ever shown; the query re-runs when the index is Ready.
    pendingQuery = query;
    hits.value = [];
    hasMore.value = false;
    view.value = { kind: "not-ready" };
    // The change it would have waited for came while it was asking.
    if (changedMeanwhile) void run(false);
    return;
  }
  pendingQuery = null;
  const value = outcome.value;
  if (value.kind === "hits") {
    hits.value = more ? [...hits.value, ...value.items] : value.items;
    hasMore.value = value.items.length === PAGE;
    view.value = { kind: "results", query, filter: c.filter, ran: true };
    if (!more) {
      focusedIndex.value = 0;
      recent.value = [query, ...recent.value.filter((q) => q !== query)].slice(0, 5);
    }
  } else if (value.kind === "too_many_property_terms") {
    hits.value = [];
    view.value = { kind: "results", query, filter: c.filter, ran: false };
    refusalFromBackend.value = true;
  } else {
    // nothing_to_search / unbalanced_quote answered anyway: an ordinary empty result.
    hits.value = [];
    hasMore.value = false;
    view.value = { kind: "results", query, filter: c.filter, ran: false };
  }
}
const refusalFromBackend = ref(false);

const BUILDING = "Building the index — search available shortly";
const offLine = computed(() => paneLine(props.indexState, "Search is off. See the status bar.", BUILDING));
// Ready again: the waiting query, or the one whose results were replaced, runs with no key or press.
watch(
  () => props.indexState?.kind,
  (kind, was) => {
    if (kind === "ready" && was !== undefined && lastQuery !== null) void run(false);
  },
);
watch(input, () => {
  refusalFromBackend.value = false;
});

onMounted(() => {
  props.ipc
    .onIndexChanged(() => {
      // The index changed: a query that was waiting for Ready runs now.
      changedMeanwhile = true;
      if (pendingQuery !== null) void run(false);
    })
    .then((off) => {
      if (disposed) off(); // resolved after unmount: do not leak the listener
      else unlisten = off;
    })
    .catch(() => undefined);
});
onBeforeUnmount(() => {
  disposed = true;
  clearTimers();
  seq += 1;
  unlisten?.();
});

function removeFilter(): void {
  const chip = filterChip.value;
  if (chip) input.value = input.value.replace(chip, "").replace(/\s+/g, " ").trim();
}

function openHit(hit: SearchHit, newTab: boolean): void {
  const block = blockOf(hit);
  // A block in a sidecar is opened in the sidecar, where the text is; the row names the asset.
  const path = block ? (hit.sidecar_path ?? hit.path) : hit.path;
  emit("open", { path, block, asset: assetHitOf(hit), newTab });
}

/** Where in an asset the hit is; `null` for a note's own hit and for a property-only one. */
function placeOf(hit: SearchHit): PlacePart[] | null {
  if (hit.location?.kind === "asset") return placeParts({ ...hit.location, mime: hit.mime ?? null });
  // "Properties" stands where a heading would (#380); in a sidecar, after what says where the properties are.
  const parts = [
    ...(hit.location && hit.sidecar_path !== null ? ["Metadata note"] : []),
    ...(blockOf(hit)?.in_properties ? ["Properties"] : []),
  ];
  return parts.length > 0 ? [{ text: parts.join(" \u00B7 "), isolate: false }] : null;
}

function approximateText(hit: SearchHit): string | null {
  if (!mayHaveChanged(hit)) return null;
  // Where a hit in the properties lands does not depend on what was indexed, so its place is not approximate;
  // the snippet may still be out of date, so the change is said.
  if (blockOf(hit)?.in_properties) return "this note has changed since it was indexed";
  return hit.location?.kind === "asset" ? APPROXIMATE_FILE : "approximate \u2014 this note has changed since it was indexed";
}

function title(hit: SearchHit): string {
  // A frontmatter title is prose; without one the row shows the file's name.
  return hit.title?.trim() ? escapeProse(hit.title) : escapeUntrusted(titleOf(hit.path, null));
}

/** The format as the file's extension, never the MIME type (search-panel.md, *Hits in binaries*). */
function formatLabel(path: string): string {
  return escapeUntrusted(extensionOf(path).toUpperCase()) || "file";
}

function rowName(hit: SearchHit): string {
  const place = placeOf(hit)?.map((part) => part.text).join("");
  const approximate = approximateText(hit);
  return (
    title(hit) +
    (place ? `, ${place}` : "") +
    (hit.snippet ? `: ${escapeProse(plainSnippet(hit.snippet))}` : "") +
    (approximate ? `, ${approximate}` : "")
  );
}

function onResultsKeydown(event: KeyboardEvent): void {
  if (hits.value.length === 0) return;
  if (event.key === "ArrowDown") moveTo(Math.min(hits.value.length - 1, focusedIndex.value + 1));
  else if (event.key === "ArrowUp") moveTo(Math.max(0, focusedIndex.value - 1));
  else if (event.key === "Enter") openHit(hits.value[focusedIndex.value], event.ctrlKey || event.metaKey);
  else return;
  event.preventDefault();
}

function onInputKeydown(event: KeyboardEvent): void {
  if (event.key === "Enter") {
    event.preventDefault();
    void run(false);
  } else if (event.key === "Backspace" && filterChip.value && input.value.trimEnd().endsWith(filterChip.value)) {
    event.preventDefault();
    removeFilter();
  }
}

/** Esc from anywhere in the panel (input or results) closes it; the host returns focus. */
function onPanelKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    emit("close");
  }
}

/**
 * Roving tabindex on the results (a plain list is not a composite widget, so no
 * aria-activedescendant): the list is the tab stop until a hit holds focus.
 */
const roving = ref(false);
const resultsEl = ref<HTMLElement | null>(null);

function moveTo(index: number): void {
  focusedIndex.value = index;
  roving.value = true;
  void nextTick(() => resultsEl.value?.querySelector<HTMLElement>(`#serat-hit-${index}`)?.focus());
}

function onResultsFocus(event: FocusEvent): void {
  if (event.target === resultsEl.value && hits.value.length > 0) moveTo(focusedIndex.value);
}

function onResultsFocusOut(event: FocusEvent): void {
  if (!resultsEl.value?.contains(event.relatedTarget as Node | null)) roving.value = false;
}

function focus(): void {
  inputEl.value?.focus();
  inputEl.value?.select();
}

function useRecent(query: string): void {
  input.value = query;
  void run(false);
}

const noResultsMessage = computed(() => {
  const v = view.value;
  if (v.kind !== "results") return "";
  return v.filter
    ? `No matches for “${v.query}” — try removing the ${v.filter} filter`
    : `No matches for “${v.query}”`;
});

const onlineOnly = computed(() => {
  const n = props.notLocal;
  if (view.value.kind !== "results" || !view.value.ran || n === null || n <= 0) return null;
  return {
    sentence: `Search does not look inside ${n} online-only ${n === 1 ? "file" : "files"}.`,
    button: n === 1 ? "Show it" : "Show them",
  };
});
const panelEl = ref<HTMLElement | null>(null);
// Focus is not lost with a list (#394): if what had it goes when the results or the recent searches give way,
// the search field takes it, where Esc still closes the panel. Asked before the page is redrawn.
watch([offLine, () => view.value.kind], () => {
  const at = document.activeElement;
  if (!at || !panelEl.value?.contains(at)) return;
  void nextTick(() => {
    if (!at.isConnected) inputEl.value?.focus();
  });
});
const unread = computed(() => {
  const n = props.unreadNotes;
  if (view.value.kind !== "results" || !view.value.ran || n === null || n <= 0) return null;
  return {
    sentence: `Search does not look inside ${n} ${n === 1 ? "note" : "notes"} Serat could not read.`,
    button: n === 1 ? "Show it" : "Show them",
  };
});
const unreadButton = ref<HTMLButtonElement | null>(null);
const unreadReturn = (): HTMLElement | null => unreadButton.value ?? inputEl.value;

const onlineOnlyButton = ref<HTMLButtonElement | null>(null);
/** Both refs are null once what they name is unmounted. */
const onlineOnlyReturn = (): HTMLElement | null => onlineOnlyButton.value ?? inputEl.value;

defineExpose({ input, run, focus });
</script>

<template>
  <section ref="panelEl" class="serat-search" aria-label="Search" data-testid="search-panel" @keydown="onPanelKeydown">
    <div class="serat-search-bar">
      <input
        ref="inputEl"
        v-model="input"
        type="search"
        class="serat-search-input"
        data-testid="search-input"
        placeholder="Search notes"
        aria-label="Search notes"
        @keydown="onInputKeydown"
      />
      <button
        v-if="filterChip"
        type="button"
        class="serat-search-chip"
        data-testid="search-chip"
        :aria-label="`Filter: ${filterChip.slice(1, -1).replace(':', ' is ')}. Press Backspace or activate to remove.`"
        @click="removeFilter"
      >
        {{ filterChip }} ×
      </button>
    </div>
    <p v-if="filterChip" class="serat-search-hint" data-testid="search-hint">{{ CASE_SENSITIVE_HINT }}</p>
    <p v-if="refusal" class="serat-search-refusal" role="status" aria-live="polite" data-testid="search-refusal">
      {{ refusal }}
    </p>
    <p v-else-if="refusalFromBackend" class="serat-search-refusal" role="status" aria-live="polite">
      {{ SECOND_FILTER_MESSAGE(filterChip ?? "[filter]") }}
    </p>

    <p v-if="offLine" class="serat-search-note" data-testid="search-off">{{ offLine }}</p>
    <div v-else-if="view.kind === 'idle'" class="serat-search-empty" data-testid="search-idle">
      <template v-if="recent.length === 0">Search note text, or narrow with <code>[key:value]</code>.</template>
      <ul v-else>
        <li v-for="q in recent" :key="q"><button type="button" @click="useRecent(q)">{{ q }}</button></li>
      </ul>
    </div>
    <div v-else-if="view.kind === 'waiting'">
      <div v-if="showSkeleton" class="serat-search-skeleton" data-testid="search-loading" aria-hidden="true">
        <div class="serat-skeleton-row"></div>
        <div class="serat-skeleton-row"></div>
      </div>
    </div>
    <p v-else-if="view.kind === 'not-ready'" class="serat-search-note" data-testid="search-not-ready">
      {{ BUILDING }}
    </p>
    <p v-else-if="view.kind === 'error'" class="serat-search-note">Search could not be run.</p>
    <div v-else-if="view.kind === 'results'">
      <!-- Not a live region: the strip speaks of it once. -->
      <p v-if="behind" class="serat-search-note" data-testid="search-behind">{{ BEHIND_IN_SEARCH }}</p>
      <p v-if="hits.length === 0 && !refusalFromBackend" class="serat-search-note" data-testid="search-none">
        {{ noResultsMessage }}
      </p>
      <template v-else>
        <p class="serat-search-count">{{ hits.length }}{{ hasMore ? "+" : "" }} result{{ hits.length === 1 ? "" : "s" }}</p>
        <div
          role="list"
          ref="resultsEl"
          :tabindex="roving ? -1 : 0"
          data-testid="search-results"
          @keydown="onResultsKeydown"
          @focus="onResultsFocus"
          @focusout="onResultsFocusOut"
        >
          <div
            v-for="(hit, i) in hits"
            :key="hit.path + ':' + (hit.location ? hit.location.block_id : i)"
            :id="`serat-hit-${i}`"
            tabindex="-1"
            role="listitem"
            class="serat-hit"
            :class="{ 'serat-hit-focused': i === focusedIndex }"
            :aria-label="rowName(hit)"
            @click="moveTo(i); openHit(hit, false)"
          >
            <div class="serat-hit-head">
              <span class="serat-hit-title"><bdi>{{ title(hit) }}</bdi></span>
              <span v-if="hit.kind === 'asset'" class="serat-hit-kind"><bdi>{{ formatLabel(hit.path) }}</bdi></span>
              <span class="serat-hit-folder"><bdi>{{ escapeUntrusted(folderOf(hit.path)) }}</bdi></span>
            </div>
            <div v-if="placeOf(hit)" class="serat-hit-place" data-testid="hit-place">
              <template v-for="(part, k) in placeOf(hit)" :key="k"
                ><bdi v-if="part.isolate">{{ part.text }}</bdi
                ><template v-else>{{ part.text }}</template></template
              >
            </div>
            <div v-if="hit.snippet" class="serat-hit-snippet">
              <bdi
                ><template v-for="(seg, k) in splitSnippet(hit.snippet)" :key="k"
                  ><b v-if="seg.match">{{ escapeProse(seg.text) }}</b
                  ><template v-else>{{ escapeProse(seg.text) }}</template></template
                ></bdi
              >
            </div>
            <div v-else-if="view.filter" class="serat-hit-field">{{ view.filter.slice(1, -1).replace(':', ': ') }}</div>
            <div v-if="approximateText(hit)" class="serat-hit-approx" data-testid="hit-approximate">
              {{ approximateText(hit) }}
            </div>
          </div>
        </div>
        <button v-if="hasMore" type="button" class="serat-search-more" data-testid="search-more" @click="run(true)">
          Load more
        </button>
      </template>
      <!-- The last two things in the results: notes left out, then files online only. -->
      <p v-if="unread" class="serat-search-online" data-testid="search-unread">
        <span id="serat-search-unread">{{ unread.sentence }}</span>
        {{ " " }}
        <button
          ref="unreadButton"
          type="button"
          aria-describedby="serat-search-unread"
          data-testid="search-unread-show"
          @click="emit('show-unread-notes', unreadReturn)"
        >
          {{ unread.button }}
        </button>
      </p>
      <p v-if="onlineOnly" class="serat-search-online" data-testid="search-online-only">
        <span id="serat-search-online-only">{{ onlineOnly.sentence }}</span>
        {{ " " }}
        <button
          ref="onlineOnlyButton"
          type="button"
          aria-describedby="serat-search-online-only"
          data-testid="search-online-only-show"
          @click="emit('show-online-only', onlineOnlyReturn)"
        >
          {{ onlineOnly.button }}
        </button>
      </p>
    </div>
  </section>
</template>

<style scoped>
.serat-search {
  padding: 0.5rem;
}
.serat-search-input {
  width: 100%;
}
.serat-search-chip {
  font-family: ui-monospace, monospace;
  color: var(--serat-text-primary);
  background: var(--serat-accent-secondary-bg);
  border: 1px solid var(--serat-accent-secondary);
  border-radius: var(--serat-radius-chip);
}
.serat-search-hint,
.serat-search-note {
  color: var(--serat-text-secondary);
}
.serat-search-online {
  color: var(--serat-text-secondary);
  overflow-wrap: anywhere;
}
.serat-search-online button {
  min-height: 24px;
  border: 0;
  background: none;
  padding: 0;
  font: inherit;
  color: var(--serat-text-primary);
  text-decoration: underline;
  cursor: pointer;
}
.serat-hit {
  cursor: pointer;
  padding: 4px 6px;
}
.serat-hit-focused {
  background: var(--serat-surface-selected);
}
.serat-hit-folder,
.serat-hit-kind {
  margin-left: 0.5em;
  font-size: 11px;
  color: var(--serat-text-secondary);
}
.serat-hit-place,
.serat-hit-approx {
  overflow-wrap: anywhere;
  font-size: 11px;
  color: var(--serat-text-secondary);
}
.serat-hit-snippet {
  font-family: Georgia, serif;
  font-size: 13px;
}
.serat-hit-snippet b {
  color: var(--serat-accent-interactive);
}
.serat-hit-field {
  font-family: ui-monospace, monospace;
  font-size: 11px;
}
.serat-skeleton-row {
  height: 32px;
  margin: 4px 0;
  opacity: 0.4;
  background: currentColor;
}
</style>
