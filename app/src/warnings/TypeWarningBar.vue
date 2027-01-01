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
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";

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
    /** The compare view lies over the editor: the bar stays, and nothing is announced by itself. */
    quiet?: () => boolean;
    /** Nothing is asked before this settles: the first paint mark. */
    after?: Promise<unknown> | null;
    view: () => EditorView | null;
    ipc?: WarningsIpc;
  }>(),
  { baseMoved: null, covered: false, quiet: () => false, after: null, ipc: () => defaultWarningsIpc },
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
  props.after,
);
const { answer, types, answerPath, checked, updating, failed, stale } = warnings;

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
const mark = ref<HTMLElement | null>(null);
/** The bar is taller than it may be and scrolls: it is then a tab stop. */
const scrolls = ref(false);
const sentenceId = useId();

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
// An answer can take away what has the focus: the focused row, or `Show all`. Before `rows` is looked at below.
watch(
  () => [rows.value, listable.value],
  () => {
    if (!hasFocus()) return;
    void nextTick(() => {
      if (document.activeElement !== document.body || !shown.value) return;
      if (open.value) focusRow(current.value);
      else (toggle.value ?? region.value)?.focus();
    });
  },
);
watch(rows, (now) => {
  if (current.value >= now.length) current.value = Math.max(0, now.length - 1);
});

/* What is read aloud comes once: when the words for a note's warnings change, not on a redraw, and not on coming
   back to a note. What arrives while the note is covered is said when it comes back. */
const live = ref("");
const saidOf = new Map<string, string>();
const SAID_NOTES = 200;
watch(
  () => props.vaultId,
  () => saidOf.clear(),
);
watch(
  () => props.path,
  () => (live.value = ""),
);
watch(
  () => [answer.value, content.value, props.covered] as const,
  ([given, now]) => {
    const path = answerPath.value;
    if (given === null || path === null || path !== props.path || props.covered || props.quiet()) return;
    const words = now ? text.spoken(now) : "";
    if (saidOf.get(path) === words) return;
    saidOf.delete(path); // the newest last, so that the oldest goes first
    saidOf.set(path, words);
    if (saidOf.size > SAID_NOTES) saidOf.delete(saidOf.keys().next().value!);
    live.value = words;
  },
);

/* The closed bar's line: the second warning goes first, then the type; below that the name is cut and the first
   warning wraps (the style's `data-level="2"`). Read and set on the element itself, within the one frame. */
const NARROW_EM = 32;
function fitLine(): void {
  const element = line.value;
  if (!element || element.dataset.level === undefined) return;
  const narrow = element.clientWidth < NARROW_EM * parseFloat(getComputedStyle(element).fontSize || "0");
  let level = narrow ? 2 : 0;
  element.dataset.level = `${level}`;
  while (level < 2 && element.scrollWidth > element.clientWidth) element.dataset.level = `${(level += 1)}`;
  // A cut name keeps at least 4em; a shorter one takes no more than its own width.
  const name = element.querySelector<HTMLElement>(".tw-name")!;
  name.style.minWidth = "0";
  name.style.minWidth = `min(4em, ${name.scrollWidth}px)`;
  // Where the first warning wraps, the line is running text, so that `; N more` follows its last word.
  const first = element.querySelector<HTMLElement>(".tw-first")!;
  if (level === 2 && first.offsetHeight > name.offsetHeight) element.dataset.level = "3";
}

/* `(as last saved)` takes no room: the closed bar is laid out without it (it is out of the flow), and it is drawn
   only where it covers nothing, at the end of the last line or beside the button. Elsewhere it is hidden from sight
   only, and stays in the bar's text. */
const MARK_GAP = 8;
function textBoxes(box: HTMLElement, skip: HTMLElement): DOMRect[] {
  const boxes: DOMRect[] = [];
  const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  for (let node = walk.nextNode(); node; node = walk.nextNode()) {
    const parent = node.parentElement!;
    if (skip.contains(parent) || parent.closest("button") || !node.textContent!.trim()) continue;
    range.selectNodeContents(node);
    const clip = parent.closest(".tw-name")?.getBoundingClientRect(); // a cut name ends at its box
    for (const r of range.getClientRects()) {
      boxes.push(clip ? new DOMRect(r.x, r.y, Math.min(r.right, clip.right) - r.x, r.height) : r);
    }
  }
  return boxes;
}

function placeMark(): void {
  const box = region.value;
  const element = mark.value;
  if (!box || !element) return;
  delete element.dataset.drawn;
  element.style.left = element.style.top = "";
  if (!box.clientWidth) return; // not laid out
  const content = textBoxes(box, element);
  const button = toggle.value?.getBoundingClientRect();
  const middle = (r: DOMRect) => r.top + r.height / 2;
  const lowest = (button ? [...content, button] : content).reduce((a, b) => (middle(b) > middle(a) ? b : a));
  const centre = middle(lowest);
  element.dataset.drawn = "";
  const size = element.getBoundingClientRect();
  const style = getComputedStyle(box);
  const outer = box.getBoundingClientRect();
  const origin = outer.left + box.clientLeft;
  let end = origin + box.clientWidth - parseFloat(style.paddingRight);
  if (button && button.top < centre + size.height / 2 && button.bottom > centre - size.height / 2) end = button.left - MARK_GAP;
  const taken = content
    .filter((r) => r.top < centre + size.height / 2 && r.bottom > centre - size.height / 2)
    .reduce((right, r) => Math.max(right, r.right + MARK_GAP), origin + parseFloat(style.paddingLeft));
  if (end - size.width < taken - 0.5) {
    delete element.dataset.drawn;
    return;
  }
  element.style.left = `${end - size.width - origin}px`;
  element.style.top = `${centre - size.height / 2 - outer.top - box.clientTop + box.scrollTop}px`;
}

function fit(): void {
  fitLine();
  placeMark();
  const box = region.value;
  scrolls.value = !!box && box.scrollHeight > box.clientHeight + 1;
}
watch([shown, open, stale, updating], () => fit(), { flush: "post" });
/* A scroll that a key started is animated and goes on after `scrollTop` is set (#470). The animation ends with the
   scroll box, so the box is taken away for one layout: nothing is painted in between, and the focus stays. */
function toTop(box: HTMLElement): void {
  if (box.scrollHeight > box.clientHeight) {
    const listAt = list.value?.scrollTop ?? 0; // Chromium keeps the open list's place by itself; another engine may not
    box.style.display = "none";
    void box.offsetHeight;
    box.style.display = "";
    if (list.value) list.value.scrollTop = listAt;
  }
  box.scrollTop = 0;
}
// From the top for each note and each new set of words.
watch(
  () => (content.value ? JSON.stringify([props.path, content.value]) : null),
  () => {
    if (region.value) toTop(region.value);
  },
  { flush: "post" },
);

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

/** What the command says when no bar is shown (type-warnings.md "With nothing to show": the first that applies). */
function nothingToSay(): string {
  if (props.indexKind !== null && props.indexKind !== "ready") return text.NOT_CHECKED_NOT_READY;
  if (failed.value) return text.CHECK_FAILED;
  const last = checked.value;
  if (last === "updating") return text.TYPES_UPDATING;
  if (last === "not_ready") return text.NOT_CHECKED_NOT_READY;
  if (last === "unread" || last === "unasked" || !answer.value) return text.NOT_CHECKED_YET;
  if (answer.value.indexed_hash !== props.baseHash()) return text.NOT_CHECKED_CHANGED;
  const line = { checked: text.NO_WARNINGS, undeclared: text.NO_DECLARED_TYPE, type_note: text.TYPE_NOTE_NO_PROBLEMS }[last];
  return props.dirty ? text.ofTheSaved(line) : line;
}

/** The command `note.type-warnings`: opens the bar and focuses it, or says why there is none. After a failed
 * request, or before the first answer, it asks and answers from what comes back. */
async function show(): Promise<void> {
  if (props.covered) return; // the command is greyed there
  if (!shown.value && (failed.value || checked.value === "unasked")) {
    const path = props.path;
    await warnings.refresh();
    if (path !== props.path || props.covered) return;
  }
  if (!shown.value) {
    const message = nothingToSay();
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
      :tabindex="scrolls ? 0 : -1"
      :aria-describedby="listable ? undefined : sentenceId"
      data-testid="type-warnings"
      @keydown="onKeydown"
    >
      <template v-if="!open">
        <p v-if="rows.length === 0" :id="sentenceId" class="type-warnings-text">
          {{ shown.name }}<template v-if="shown.type !== null">, {{ shown.type }}</template>: {{ text.notListed(shown.total) }}
          <span v-if="updating" class="type-warnings-note">{{ text.TYPES_UPDATING }}</span>
        </p>
        <p v-else-if="whole" :id="sentenceId" class="type-warnings-text">
          {{ shown.name }}<template v-if="shown.type !== null">, {{ shown.type }}</template>:
          <template v-for="(part, i) in rows[0]!.sentence" :key="i"><code v-if="part.mono">{{ part.text }}</code><template v-else>{{ part.text }}</template></template>
          <span v-if="updating" class="type-warnings-note">{{ text.TYPES_UPDATING }}</span>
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
        <span v-if="rows.length > 0 && !whole && updating" class="type-warnings-note">{{ text.TYPES_UPDATING }}</span>
        <span v-if="stale" ref="mark" class="type-warnings-note type-warnings-mark">{{ text.AS_LAST_SAVED }}</span>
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
  position: relative;
  overflow-y: auto;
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
  justify-content: flex-start;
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
/* Out of the flow: hidden from sight until `placeMark` finds it a place. */
.type-warnings-mark {
  position: absolute;
  top: 0;
  left: 0;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.type-warnings-mark[data-drawn] {
  width: auto;
  height: auto;
  clip-path: none;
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
.type-warnings-line[data-level="2"] .tw-type,
.type-warnings-line[data-level="3"] .tw-type {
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
.type-warnings-line[data-level="3"] {
  display: block;
  white-space: pre-wrap;
}
.type-warnings-line[data-level="3"] > .tw-name {
  display: inline-block;
  max-width: 4em;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: pre;
  vertical-align: bottom;
}
.type-warnings-line[data-level="3"] > .tw-more-one {
  white-space: nowrap;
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
