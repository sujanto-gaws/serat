<!--
  Type warnings on the open note (screens/type-warnings.md; #370, #379; FR-STR-01, FR-STR-02, FR-STR-05,
  NFR-PRF-02, NFR-USE-01, NFR-USE-02, NFR-USE-03; US-09; ADR-0021). A bar at the bottom of the editor pane: part
  of the layout, so it covers no text, and it takes no focus by itself. It words what `note_warnings` answered
  and reads nothing from the buffer. "Go to" is the second step and is not built.

  The outer element is always there, so that one observer sees every change of its height; the live region is
  outside what can be hidden.
-->
<script setup lang="ts">
import type { EditorView } from "@codemirror/view";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

import type { IndexState } from "@/ipc/generated/IndexState";
import { keepCaretInView } from "./keepCaret";
import * as text from "./typeWarningText";
import { defaultWarningsIpc, useNoteWarnings, type WarningsIpc } from "./useNoteWarnings";

const props = withDefaults(
  defineProps<{
    path: string | null;
    vaultId: string | null;
    indexKind: IndexState["kind"] | null;
    dirty: boolean;
    baseHash: () => string | null;
    baseMoved?: string | null;
    /** A viewer or the online-only pane stands in the note's place. */
    covered?: boolean;
    view: () => EditorView | null;
    ipc?: WarningsIpc;
  }>(),
  { baseMoved: null, covered: false, ipc: () => defaultWarningsIpc },
);

const emit = defineEmits<{
  /** Focus is to go back to the document. */
  "focus-editor": [];
  /** The command's answer when there is nothing to show, for the strip's messages. */
  say: [message: string];
}>();

const warnings = useNoteWarnings(
  {
    path: () => props.path,
    vaultId: () => props.vaultId,
    indexKind: () => props.indexKind,
    dirty: () => props.dirty,
    baseHash: () => props.baseHash(),
    baseMoved: () => props.baseMoved,
  },
  props.ipc,
);
const { answer, types, answerPath, checked, updating, stale } = warnings;

const content = computed(() => {
  if (answer.value === null || answerPath.value === null || answerPath.value !== props.path) return null;
  return props.indexKind === null || props.indexKind === "ready"
    ? text.barContent(answerPath.value, answer.value, types.value)
    : null;
});
const shown = computed(() => (props.covered ? null : content.value));
const rows = computed(() => shown.value?.rows ?? []);
/** A single row with nothing unlisted is said whole in the closed bar. */
const whole = computed(() => shown.value !== null && rows.value.length === 1 && shown.value.received === shown.value.total);
const listable = computed(() => rows.value.length > 0 && !whole.value);
const unreadableRows = computed(() => rows.value.filter((r) => r.unreadable).length);
const unlisted = computed(() => (shown.value ? shown.value.total - shown.value.received : 0));

const open = ref(false);
const current = ref(0);
const bar = ref<HTMLElement | null>(null);
const region = ref<HTMLElement | null>(null);
const line = ref<HTMLElement | null>(null);
const toggle = ref<HTMLButtonElement | null>(null);
const list = ref<HTMLElement | null>(null);

const hasFocus = () => !!bar.value?.contains(document.activeElement);

watch(
  () => props.path,
  () => {
    open.value = false;
    current.value = 0;
  },
);
watch(listable, (can) => {
  if (can || !open.value) return;
  const held = hasFocus();
  open.value = false;
  if (held) void nextTick(() => region.value?.focus());
});
// The bar goes while it holds focus: never to <body>. Before the DOM update, so the question can still be asked.
watch(
  () => shown.value === null,
  (gone) => {
    if (gone && hasFocus()) void nextTick(() => emit("focus-editor"));
  },
);
watch(rows, (now) => {
  if (current.value >= now.length) current.value = Math.max(0, now.length - 1);
});

/* What is read aloud comes once: when the words for a note's warnings change, not on a redraw, and not on coming
   back to a note. */
const live = ref("");
const saidOf = new Map<string, string>();
watch(
  () => props.vaultId,
  () => saidOf.clear(),
);
watch(
  () => props.path,
  () => (live.value = ""),
);
watch(
  () => [answer.value, content.value] as const,
  ([given, now]) => {
    const path = answerPath.value;
    if (given === null || path === null || path !== props.path || props.covered) return;
    const words = now ? text.spoken(now) : "";
    if (saidOf.get(path) === words) return;
    saidOf.set(path, words);
    live.value = words;
  },
);

/* The closed bar's line: the second warning goes first, then the type; below that the name is cut and the first
   warning wraps (the style's `data-level="2"`). Read and set on the element itself, within the one frame. */
const NARROW_EM = 32;
function fit(): void {
  const element = line.value;
  if (!element || element.dataset.level === undefined) return;
  const narrow = element.clientWidth < NARROW_EM * parseFloat(getComputedStyle(element).fontSize || "0");
  let level = narrow ? 2 : 0;
  element.dataset.level = `${level}`;
  while (level < 2 && element.scrollWidth > element.clientWidth) element.dataset.level = `${(level += 1)}`;
}
watch([shown, open, stale, updating], () => fit(), { flush: "post" });

let height = 0;
let observer: ResizeObserver | null = null;
onMounted(() => {
  if (typeof ResizeObserver === "undefined") return;
  observer = new ResizeObserver(() => {
    fit();
    const now = bar.value?.getBoundingClientRect().height ?? 0;
    const view = props.view();
    if (now > height && view) keepCaretInView(view, now - height);
    height = now;
  });
  if (bar.value) observer.observe(bar.value);
});
onBeforeUnmount(() => observer?.disconnect());

function focusRow(index: number): void {
  current.value = Math.max(0, Math.min(index, rows.value.length - 1));
  void nextTick(() => (list.value?.children[current.value] as HTMLElement | undefined)?.focus());
}

function press(): void {
  toggle.value?.focus(); // a click does not focus a button in every engine, and Esc is heard with focus in here
  open.value = !open.value;
  if (open.value) current.value = 0;
  void nextTick(() => toggle.value?.focus());
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    if (open.value) {
      open.value = false;
      void nextTick(() => toggle.value?.focus());
    } else emit("focus-editor");
    return;
  }
  if (!open.value || !list.value?.contains(event.target as Node)) return;
  const to = { ArrowDown: current.value + 1, ArrowUp: current.value - 1, Home: 0, End: rows.value.length - 1 }[event.key];
  if (to === undefined) return;
  event.preventDefault();
  focusRow(to);
}

const NOTHING: Record<typeof checked.value, string> = {
  checked: text.NO_WARNINGS,
  type_note: text.NO_WARNINGS,
  undeclared: text.NO_DECLARED_TYPE,
  updating: text.TYPES_UPDATING,
  unread: text.NOT_CHECKED_YET,
  unasked: text.NOT_CHECKED_YET,
  not_ready: text.NOT_CHECKED_NOT_READY,
};

/** The command `note.type-warnings`: opens the bar and focuses it, or says why there is none (`blocked`: the
 * host's reason, when something covers the note). */
async function show(blocked: string | null = null): Promise<void> {
  if (blocked !== null || !shown.value) {
    const message = blocked ?? NOTHING[props.indexKind !== null && props.indexKind !== "ready" ? "not_ready" : checked.value];
    live.value = ""; // said again each time it is asked
    await nextTick();
    live.value = message;
    emit("say", message);
    return;
  }
  if (!listable.value) {
    region.value?.focus();
    return;
  }
  open.value = true;
  focusRow(0);
}

defineExpose({ show });
</script>

<template>
  <div ref="bar" class="type-warnings-slot">
    <div
      v-if="shown"
      ref="region"
      class="type-warnings"
      :class="{ open }"
      role="region"
      :aria-label="`Type warnings, ${shown.name}`"
      tabindex="-1"
      data-testid="type-warnings"
      @keydown="onKeydown"
    >
      <template v-if="!open">
        <p v-if="rows.length === 0" class="type-warnings-text">
          {{ shown.name }}<template v-if="shown.type !== null">, {{ shown.type }}</template>: {{ text.notListed(shown.total) }}
          <span v-if="updating" class="type-warnings-note">{{ text.TYPES_UPDATING }}</span>
          <span v-if="stale" class="type-warnings-note">{{ text.AS_LAST_SAVED }}</span>
        </p>
        <p v-else-if="whole" class="type-warnings-text">
          {{ shown.name }}<template v-if="shown.type !== null">, {{ shown.type }}</template>:
          <template v-for="(part, i) in rows[0]!.sentence" :key="i"><code v-if="part.mono">{{ part.text }}</code><template v-else>{{ part.text }}</template></template>
          <span v-if="updating" class="type-warnings-note">{{ text.TYPES_UPDATING }}</span>
          <span v-if="stale" class="type-warnings-note">{{ text.AS_LAST_SAVED }}</span>
        </p>
        <p v-else ref="line" class="type-warnings-line" data-level="0">
          <span class="tw-name">{{ shown.name }}</span>
          <span v-if="shown.type !== null" class="tw-type">, {{ shown.type }}</span>
          <span class="tw-colon">: </span>
          <span class="tw-first">{{ rows[0]!.short }}</span>
          <span v-if="rows[1]" class="tw-second">; {{ rows[1].short }}</span>
          <span v-if="text.moreThan(shown, 2) > 0" class="tw-more-two">; {{ text.moreThan(shown, 2) }} more</span>
          <span v-if="text.moreThan(shown, 1) > 0" class="tw-more-one">; {{ text.moreThan(shown, 1) }} more</span>
        </p>
        <!-- Outside the line, so that it never takes the first warning's room. -->
        <span v-if="rows.length > 0 && !whole && (updating || stale)" class="type-warnings-note">
          <span v-if="updating">{{ text.TYPES_UPDATING }} </span><span v-if="stale">{{ text.AS_LAST_SAVED }}</span>
        </span>
      </template>
      <template v-else>
        <h2 class="type-warnings-heading">{{ shown.heading }}</h2>
        <ul ref="list" class="type-warnings-list">
          <li
            v-for="(row, i) in rows"
            :key="row.key"
            :tabindex="i === current ? 0 : -1"
            :data-field="row.field"
            @focus="current = i"
          ><template v-for="(part, j) in unreadableRows > 1 && row.unreadable ? row.unreadable.without : row.sentence" :key="j"><code v-if="part.mono">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></li>
        </ul>
        <p v-if="unreadableRows > 1" class="type-warnings-text">{{ text.LEFT_OUT_ALL }}</p>
        <p v-if="unlisted > 0" class="type-warnings-text">and {{ unlisted }} more not listed</p>
        <p v-if="updating || stale" class="type-warnings-text type-warnings-note">
          <span v-if="updating">{{ text.TYPES_UPDATING }} </span><span v-if="stale">{{ text.AS_LAST_SAVED }}</span>
        </p>
      </template>
      <button
        v-if="listable"
        ref="toggle"
        type="button"
        class="type-warnings-toggle"
        :aria-expanded="open"
        data-testid="type-warnings-toggle"
        @click="press"
      >
        {{ open ? "Show fewer" : "Show all" }}
      </button>
    </div>
    <span class="sr-only" role="status" aria-atomic="true" data-testid="type-warnings-live">{{ live }}</span>
  </div>
</template>

<style>
.type-warnings-slot {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  min-height: 0;
  max-height: 40%; /* of the pane, when the list is open */
}
/* The warning band of the query block. */
.type-warnings {
  container: type-warnings / inline-size;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--serat-space-2) var(--serat-space-4);
  min-height: 0;
  max-height: 100%;
  padding: var(--serat-space-3) var(--serat-space-5);
  border-top: 1px solid var(--serat-border-hairline);
  border-left: 3px solid var(--serat-accent-secondary);
  background: var(--serat-accent-secondary-bg);
  color: var(--serat-text-primary);
  font-family: var(--serat-font-ui);
  font-size: 13px;
  line-height: 1.5;
  overflow-wrap: anywhere;
  user-select: text;
}
.type-warnings.open {
  flex-direction: column;
  flex-wrap: nowrap;
  align-items: stretch;
}
.type-warnings:focus-visible,
.type-warnings li:focus-visible,
.type-warnings-toggle:focus-visible {
  outline: var(--serat-focus-ring);
  outline-offset: -2px;
}
.type-warnings p,
.type-warnings h2,
.type-warnings ul {
  margin: 0;
  padding: 0;
}
.type-warnings h2 {
  font-size: inherit;
}
.type-warnings code {
  font-family: var(--serat-font-mono);
  white-space: pre-wrap;
}
.type-warnings-text,
.type-warnings-line {
  flex: 1 1 0;
  min-width: 0;
}
.type-warnings.open .type-warnings-text {
  flex: 0 0 auto;
}
.type-warnings-note {
  color: var(--serat-text-secondary);
}
.type-warnings-list {
  flex: 0 1 auto;
  min-height: 1.5em;
  max-height: calc(8 * (1.5em + var(--serat-space-2))); /* eight rows */
  overflow-y: auto;
  list-style: none;
}
.type-warnings-list li {
  min-height: 24px;
  padding-block: var(--serat-space-1);
}
.type-warnings-line {
  display: flex;
  align-items: baseline;
  overflow: hidden;
  white-space: pre;
}
.type-warnings-line > span {
  flex: none;
}
.type-warnings-line .tw-more-one {
  display: none;
}
.type-warnings-line:not([data-level="0"]) .tw-second,
.type-warnings-line:not([data-level="0"]) .tw-more-two,
.type-warnings-line[data-level="2"] .tw-type {
  display: none;
}
.type-warnings-line:not([data-level="0"]) .tw-more-one {
  display: inline;
}
/* The first field is always named: the name gives way long before the first warning, which then wraps rather
   than being cut. */
.type-warnings-line[data-level="2"] > .tw-name {
  flex: 0 1000 auto;
  min-width: 4em;
  overflow: hidden;
  text-overflow: ellipsis;
}
.type-warnings-line[data-level="2"] > .tw-first {
  flex: 0 1 auto;
  min-width: 0;
  white-space: pre-wrap;
}
.type-warnings-toggle {
  flex: none;
  min-width: 24px;
  min-height: 24px;
  padding: 2px 10px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  line-height: 18px;
  cursor: pointer;
}
.type-warnings.open .type-warnings-toggle {
  align-self: flex-end;
}
@container type-warnings (max-width: 32em) {
  .type-warnings-line,
  .type-warnings-text {
    flex-basis: 100%; /* the button takes its own line */
  }
}
</style>
