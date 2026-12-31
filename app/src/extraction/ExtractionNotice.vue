<!--
  Extraction off or unavailable (#261; index-state-copy.md; components.md §1; FR-BIN-07..10, NFR-USE-03,
  ADR-0024 Amendment 3). One quiet status-strip fact, absent for `on` or an absent field. It is a disclosure:
  the panel holds the whole line (the strip may ellipsise it), the description, and a dismissal that lasts
  until Serat closes and only for that reason. Announced once, politely, when the fact appears or changes.
  What the back end reported (#386, Amendment 9 §5) is in the panel alone, as plain text: never in the line,
  the tooltip, the description or the announcement.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import { describeExtraction } from "@/extraction/extractionText";
import type { ExtractionStatus } from "@/ipc/generated/ExtractionStatus";
import { escapeProse } from "@/refused/refusedText";

/** `IndexStatus.extraction`; `null` = absent (not started yet, or no vault open). */
const props = defineProps<{ status: ExtractionStatus | null }>();

const emit = defineEmits<{
  /** The fact left while it held focus (dismissed, or extraction came on): the host picks where focus goes. */
  "focus-fallback": [];
}>();

const dismissed = ref(new Set<string>());
const fact = computed(() => describeExtraction(props.status));
const shown = computed(() => (fact.value && !dismissed.value.has(fact.value.key) ? fact.value : null));

const announcement = ref("");
const open = ref(false);
const root = ref<HTMLElement | null>(null);
const button = ref<HTMLButtonElement | null>(null);

watch(
  () => shown.value?.key ?? null,
  (key) => {
    announcement.value = shown.value?.text ?? ""; // clearing says nothing
    if (key !== null) return;
    open.value = false;
    // Runs before the DOM update, so the focused element is still there to be asked about.
    if (root.value?.contains(document.activeElement)) void nextTick(() => emit("focus-fallback"));
  },
);

function close(): void {
  open.value = false;
  button.value?.focus();
}

function dismiss(): void {
  if (fact.value) dismissed.value.add(fact.value.key);
}

function onKeydown(event: KeyboardEvent): void {
  if (!open.value || event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  close();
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
  <span class="extraction-notice">
    <span class="sr-only" role="status" aria-live="polite" aria-atomic="true" data-testid="extraction-live">{{ announcement }}</span>
    <span v-if="shown" ref="root" class="extraction-fact" @focusout="onFocusout" @keydown="onKeydown">
      <button
        ref="button"
        type="button"
        class="extraction-toggle"
        :title="shown.detail"
        :aria-expanded="open"
        aria-controls="extraction-panel"
        aria-describedby="extraction-detail"
        data-testid="extraction-toggle"
        @click="open = !open"
      >
        <span class="extraction-line">{{ shown.text }}</span>
      </button>
      <span id="extraction-detail" class="sr-only">{{ shown.detail }}</span>
      <div v-show="open" id="extraction-panel" class="extraction-panel" data-testid="extraction-panel">
        <p>{{ shown.text }}</p>
        <p class="extraction-secondary">{{ shown.detail }}</p>
        <div v-if="shown.reported" role="group" aria-labelledby="extraction-reported-title" data-testid="extraction-reported">
          <p id="extraction-reported-title">What was reported</p>
          <p class="extraction-reported-text"><bdi>{{ escapeProse(shown.reported) }}</bdi></p>
          <p class="extraction-secondary">If you can put this right, do so, then open the vault again.</p>
        </div>
        <button type="button" class="extraction-dismiss" data-testid="extraction-dismiss" @click="dismiss">
          Hide until Serat closes
        </button>
      </div>
    </span>
  </span>
</template>

<style>
/* Narrow windows (index-state-copy.md): this line gives way by ellipsising, like the index state. */
.extraction-notice {
  display: contents; /* no box of its own: an absent fact must not take a strip gap */
}
.extraction-fact {
  position: relative;
  display: flex;
  min-width: 0;
}
/* Padding cancelled by margin: a 24px target without growing the strip. */
.extraction-toggle {
  display: flex;
  align-items: center;
  min-width: 0;
  min-height: 24px;
  padding: 3px 0;
  margin: -3px 0;
  border: 0;
  background: none;
  font: inherit;
  color: var(--serat-text-secondary);
  cursor: pointer;
}
.extraction-line {
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.extraction-toggle:hover,
.extraction-toggle:focus-visible {
  color: var(--serat-text-primary);
  text-decoration: underline;
}
.extraction-toggle:focus-visible {
  outline: var(--serat-focus-ring);
  outline-offset: var(--serat-focus-ring-offset);
}
.extraction-panel {
  position: absolute;
  bottom: calc(100% + 6px);
  left: 0;
  z-index: 40;
  width: min(440px, 90vw);
  /* Never taller than the window above the 30px strip and the 6px gap. */
  max-height: calc(100vh - 36px);
  overflow: auto;
  padding: 10px 12px;
  background: var(--serat-surface-overlay);
  color: var(--serat-text-primary);
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-md);
  box-shadow: var(--serat-elevation-overlay);
}
.extraction-panel p {
  margin: 0 0 8px;
}
.extraction-secondary {
  color: var(--serat-text-secondary);
}
.extraction-panel .extraction-reported-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
}
.extraction-dismiss {
  min-height: 24px;
}
@media (max-width: 719px) {
  .extraction-fact {
    position: static;
  }
  .extraction-panel {
    right: 0;
    bottom: 36px;
    width: auto;
  }
}
</style>
