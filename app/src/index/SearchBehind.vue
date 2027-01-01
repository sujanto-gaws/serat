<!--
  An index that has fallen behind, in the status strip (index-state-copy.md, "Search is behind"; #423;
  FR-NAV-02, FR-VLT-04, NFR-USE-01, NFR-REL-01). In the index state's place: a disclosure with the non-modal
  panel, built as that of an unavailable index is, with the same classes (IndexUnavailable.vue has their
  styles). There is nothing to do but read, so no button but this one. The panel never opens by itself.
  It is its own text and never shrinks. While a `not saved` line stands it is shorter, but keeps the width the
  index state would have and gives way as it would, so that the more important line is never cut further for
  search's sake.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import type { BehindCause } from "@/index/behind";
import * as text from "@/index/indexText";
import { usePanelPlacement } from "@/strip/panelPlacement";
import { useScrollFocus } from "@/strip/useScrollFocus";

const props = defineProps<{
  /** `null`: not behind, and then nothing is drawn. */
  cause: BehindCause | null;
  /** A `not saved` line stands on the strip: no line about the saved notes is then added. */
  unsaved: boolean;
  /** The line is a save that is waited for, and nothing has failed: its dot is the strip's. */
  pending?: boolean;
  /** The index state's own text: it holds that text's place while `unsaved`. */
  stateText: string;
  /** The developer timings, after the words in the `title` (as on the index state). */
  timings: string[];
}>();

const emit = defineEmits<{
  /** The item left while it held focus: the host picks where focus goes. */
  "focus-fallback": [];
}>();

const title = computed(() => [text.SEARCH_MAY_MISS, ...props.timings].filter(Boolean).join("\n"));

const open = ref(false);
const root = ref<HTMLElement | null>(null);
const button = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
usePanelPlacement(() => open.value, button, panel);
const overflows = useScrollFocus(panel);

watch(
  () => props.cause === null,
  (gone) => {
    if (!gone) return;
    open.value = false;
    // Runs before the DOM update, so the focused element is still there to be asked about.
    if (root.value?.contains(document.activeElement)) void nextTick(() => emit("focus-fallback"));
  },
);

function toggle(event: Event): void {
  // A click does not focus a button in every engine, and Esc is heard only with focus in here.
  (event.currentTarget as HTMLElement).focus();
  open.value = !open.value;
}

function onKeydown(event: KeyboardEvent): void {
  if (!open.value || event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  open.value = false;
  button.value?.focus();
}

/** Focus moved elsewhere: close and leave focus where it went. */
function onFocusout(event: FocusEvent): void {
  const next = event.relatedTarget as Node | null;
  if (next && !root.value?.contains(next)) open.value = false;
}

function onPointerDown(event: Event): void {
  if (open.value && !root.value?.contains(event.target as Node)) open.value = false;
}
document.addEventListener("pointerdown", onPointerDown, true);
onBeforeUnmount(() => document.removeEventListener("pointerdown", onPointerDown, true));
</script>

<template>
  <span v-if="cause !== null" ref="root" class="index-off index-behind" :class="{ 'index-behind-short': unsaved }" @focusout="onFocusout" @keydown="onKeydown">
    <!-- Not seen, not read and no part of the button: only the width of what stood here. -->
    <span v-if="unsaved" class="index-behind-space" aria-hidden="true">{{ stateText }}</span>
    <button
      ref="button"
      type="button"
      class="index-off-toggle strip-button"
      :title="title"
      aria-describedby="index-behind-description"
      :aria-expanded="open"
      aria-controls="behind-panel"
      data-testid="behind-toggle"
      @click="toggle"
    >
      <span class="index-off-words">{{ text.SEARCH_IS_BEHIND }}</span>
      <span class="index-off-short">{{ text.SEARCH_BEHIND_SHORT }}</span>
      <span class="index-off-what">{{ text.WHAT_TO_DO }}</span>
    </button>
    <span id="index-behind-description" hidden>{{ text.SEARCH_MAY_MISS }}</span>
    <div
      v-show="open"
      ref="panel"
      id="behind-panel"
      class="index-off-panel strip-panel"
      role="dialog"
      aria-labelledby="behind-panel-title"
      :tabindex="overflows ? 0 : -1"
      data-testid="behind-panel"
    >
      <h2 id="behind-panel-title">{{ text.SEARCH_MAY_MISS }}</h2>
      <p v-if="unsaved" data-testid="behind-unsaved">
        <span class="index-behind-dot" :class="{ pending }" aria-hidden="true"></span>{{ text.BEHIND_UNSAVED }}
      </p>
      <p>{{ text.BEHIND_BODY }}</p>
      <p data-testid="behind-cause">{{ text.BEHIND_CAUSE[cause] }}</p>
      <p v-if="!unsaved" data-testid="behind-safe">{{ text.behindSafeLine(cause) }}</p>
    </div>
  </span>
</template>

<style>
/* Its own text, never shrinking (not as `.index-off`, the index state's way). */
.statusbar .index-off.index-behind {
  flex: 0 0 auto;
}
.statusbar .index-behind button.index-off-toggle {
  min-width: 24px;
}
/* While a `not saved` line stands: as wide as the index state, and giving way as it does (`.statusbar .index`).
   Its text and the button share one cell. No `overflow` here: it would cut the button's 24px target. */
.statusbar .index-off.index-behind.index-behind-short {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  flex: 1000 1 14em;
  max-width: max-content;
}
.index-behind-space {
  grid-area: 1 / 1;
  overflow: hidden;
  visibility: hidden;
}
.statusbar .index-behind-short button.index-off-toggle {
  grid-area: 1 / 1;
  justify-self: start;
}
/* The short form, as below the compact width, also while a `not saved` line stands. */
.statusbar .index-behind-short .index-off-words,
.statusbar .index-behind-short .index-off-what {
  display: none;
}
.statusbar .index-behind-short .index-off-short {
  display: inline;
  text-decoration: underline;
}
.index-behind-dot {
  display: inline-block;
  width: 6px;
  height: 6px;
  margin-right: 6px;
  vertical-align: middle;
  border-radius: 50%;
  background: var(--serat-accent-error);
}
.index-behind-dot.pending {
  background: var(--serat-unsaved-dot);
}
</style>
