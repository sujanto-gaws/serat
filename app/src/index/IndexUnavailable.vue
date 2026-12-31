<!--
  An unavailable index in the status strip (index-state-copy.md, "Index unavailable"; architecture.md §3.4,
  "Trying an unavailable index again"; #394; FR-VLT-04, NFR-REL-01, NFR-USE-01). In the index state's place: a
  disclosure with the non-modal panel, and `Try again` beside it. That the notes are not affected is said first.
  The panel never opens by itself. The store holds the try; this only draws it and asks for one.
  The message is the backend's: rendered as text.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import * as text from "@/index/indexText";
import { escapeUntrusted } from "@/refused/refusedText";
import { usePanelPlacement } from "@/strip/panelPlacement";
import { useScrollFocus } from "@/strip/useScrollFocus";

const props = defineProps<{
  /** `Unavailable`'s message; `null` in every other state, and then nothing is drawn. */
  message: string | null;
  /** A *Try again* ended here. */
  failed: boolean;
  /** The button whose press is under way, until the state leaves `Unavailable`. */
  trying: "strip" | "panel" | null;
  /** The developer timings, after the words in the `title` (as on the index state). */
  timings: string[];
}>();

const emit = defineEmits<{
  retry: [from: "strip" | "panel"];
  /** The item left while it held focus: the host picks where focus goes. */
  "focus-fallback": [];
}>();

const words = computed(() => (props.failed ? text.SEARCH_STILL_OFF : text.SEARCH_IS_OFF));
const title = computed(() => [words.value, ...props.timings].filter(Boolean).join("\n"));

const open = ref(false);
const root = ref<HTMLElement | null>(null);
const button = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
usePanelPlacement(() => open.value, button, panel);
const overflows = useScrollFocus(panel);

watch(
  () => props.message === null,
  (gone) => {
    if (!gone) return;
    open.value = false;
    // Runs before the DOM update, so the focused element is still there to be asked about.
    if (root.value?.contains(document.activeElement)) void nextTick(() => emit("focus-fallback"));
  },
);

function press(from: "strip" | "panel", event: Event): void {
  // A click does not focus a button in every engine, and the pressed one keeps focus while the try runs.
  (event.currentTarget as HTMLElement).focus();
  if (props.trying === null) emit("retry", from);
}

/** The window narrowed under the strip's `Try again`, which hides it: its focus would be left on <body>, so it
 * goes where the host puts it, as for the title bar's buttons (#412). */
function onStripRetryFocusout(event: FocusEvent): void {
  if (event.relatedTarget || !window.matchMedia?.("(max-width: 719px)").matches) return;
  void nextTick(() => emit("focus-fallback"));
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
  <span v-if="message !== null" ref="root" class="index-off" @focusout="onFocusout" @keydown="onKeydown">
    <button
      ref="button"
      type="button"
      class="index-off-toggle strip-button"
      :title="title"
      aria-describedby="index-off-words"
      :aria-expanded="open"
      aria-controls="index-panel"
      data-testid="index-off-toggle"
      @click="open = !open"
    >
      <span id="index-off-words" class="index-off-words">{{ words }}</span>
      <span class="index-off-short">{{ text.SEARCH_OFF_SHORT }}</span>
      <span class="index-off-what">{{ text.WHAT_TO_DO }}</span>
    </button>
    <!-- Before the strip's Try again in the DOM, so that Tab from the open button goes into the panel. It is
         placed by the window, not by this. -->
    <div
      v-show="open"
      ref="panel"
      id="index-panel"
      class="index-off-panel strip-panel"
      role="dialog"
      aria-labelledby="index-panel-title"
      :tabindex="overflows ? 0 : -1"
      data-testid="index-panel"
    >
      <h2 id="index-panel-title">{{ words }}</h2>
      <p v-if="failed" data-testid="index-tried">{{ text.TRIED_AGAIN }}</p>
      <p>{{ text.PANEL_BODY }}</p>
      <p>{{ text.PANEL_ADVICE }}</p>
      <p class="index-off-details">Details: <bdi>{{ escapeUntrusted(message) }}</bdi></p>
      <button
        type="button"
        class="index-off-retry"
        :aria-disabled="trying !== null || undefined"
        data-testid="index-panel-retry"
        @click="press('panel', $event)"
      >
        {{ trying === "panel" ? text.TRYING_AGAIN : text.TRY_AGAIN }}
      </button>
    </div>
    <button
      type="button"
      class="index-off-retry index-off-strip-retry strip-button"
      :aria-disabled="trying !== null || undefined"
      data-testid="index-strip-retry"
      @click="press('strip', $event)"
      @focusout="onStripRetryFocusout"
    >
      {{ trying === "strip" ? text.TRYING_AGAIN : text.TRY_AGAIN }}
    </button>
  </span>
</template>

<style>
/* Crowded strip (index-state-copy.md): the words are cut by ellipsis down to 14em; "What to do" and
   "Try again" are never cut. */
.statusbar .index-off {
  display: flex;
  align-items: center;
  gap: 1rem;
  flex: 1000 1 19em; /* never narrower than the two buttons: 14em of words and "Try again" */
  max-width: max-content;
}
.statusbar button.index-off-toggle {
  display: flex;
  align-items: center;
  gap: 0.5em;
  min-width: 14em;
  padding-inline: 0;
  border: 0;
  background: none;
  font: inherit;
  color: var(--serat-text-secondary);
  cursor: pointer;
}
.index-off-words {
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.index-off-short {
  display: none;
  white-space: nowrap;
}
.index-off-what {
  flex: none;
  white-space: nowrap;
  text-decoration: underline;
}
.index-off-toggle:hover,
.index-off-toggle:focus-visible {
  color: var(--serat-text-primary);
}
.index-off-toggle:focus-visible,
.index-off-retry:focus-visible {
  outline: var(--serat-focus-ring);
  outline-offset: var(--serat-focus-ring-offset);
}
/* The panel button style, as `Compare`. */
.index-off-retry {
  flex: none;
  min-height: 24px;
  padding: 2px 10px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  white-space: nowrap;
  cursor: pointer;
}
.statusbar button.index-off-strip-retry {
  padding-block: 2px;
  line-height: 16px; /* 16 + 4 + 2: 24px within the strip's line */
}
.index-off-retry[aria-disabled="true"] {
  color: var(--serat-text-tertiary);
  cursor: default;
}
.index-off-panel {
  width: min(440px, 90vw); /* no height cap of its own: the room above the strip is the limit */
  overflow-x: hidden;
  padding: 10px 12px;
  background: var(--serat-surface-overlay);
  color: var(--serat-text-primary);
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-md);
  box-shadow: var(--serat-elevation-overlay);
  overflow-wrap: anywhere;
  user-select: text;
}
.index-off-panel h2 {
  margin: 0 0 8px;
  font-size: inherit;
}
.index-off-panel p {
  margin: 0 0 8px;
}
.index-off-details {
  color: var(--serat-text-secondary);
}
@media (max-width: 719px) {
  .statusbar .index-off {
    flex: 0 0 auto; /* the short form is its own text */
  }
  .statusbar button.index-off-toggle {
    min-width: 24px;
  }
  .index-off-words,
  .index-off-what,
  .statusbar button.index-off-strip-retry {
    display: none;
  }
  .index-off-short {
    display: inline;
    text-decoration: underline; /* there it is the only way to the panel, and grey text does not show it */
  }
}
</style>
