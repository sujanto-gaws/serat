<!--
  The not-saved line (#374; screens/editor.md, "The not-saved line"; FR-EDT-01, NFR-REL-01, NFR-USE-02).
  One status-strip item, absent when there is nothing to say, built as the extraction panel is: a button
  with the first line, opening a non-modal panel with every line in full. Only losses can be dismissed; a
  failure that still holds goes when the text is safe. The host speaks, so nothing here is a live region.
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";

import { LOST_AFTER, LOST_BEFORE, lostLine } from "@/save/saveFailureText";
import { usePanelPlacement } from "@/strip/panelPlacement";
import { useScrollFocus } from "@/strip/useScrollFocus";

const props = defineProps<{
  /** Notes of a closed vault whose last changes were not written, as escaped paths. */
  lost: string[];
  /** The open note's "not saved" lines, in the order shown. */
  failures: string[];
  /** What the system said of the failed save, which is then the first failure; escaped. */
  system?: string | null;
  /** A vault switch that was just refused: its line and what to do. A new `seq` opens the panel. */
  refused?: { line: string; guidance: string; seq: number; focus?: boolean } | null;
  /** A vault switch or another note that waits for a save (#441): its line, words and button. */
  waiting?: { line: string; words: string[]; button: string; seq: number; focus: boolean } | null;
}>();

const emit = defineEmits<{
  /** Drop every loss line. */
  dismiss: [];
  /** The waiting panel's button: give the switch or the open up. */
  stay: [];
  /** The item left while it held focus: the host puts it in the editor. */
  "focus-editor": [];
}>();

/** The line the panel is a dialog about, when there is one. */
const notice = computed(() => {
  if (props.waiting) return props.waiting;
  const refused = props.refused;
  return refused ? { line: refused.line, words: [refused.guidance], button: null, seq: refused.seq, focus: refused.focus !== false } : null;
});
const lines = computed(() => [
  ...props.lost.map(lostLine),
  ...(notice.value ? [notice.value.line] : []),
  ...props.failures,
]);
const more = computed(() => lines.value.length - 1);

const open = ref(false);
const root = ref<HTMLElement | null>(null);
const button = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
usePanelPlacement(() => open.value, button, panel);
const overflows = useScrollFocus(panel);
/* The one panel that opens by itself, and only where the person has done nothing else since asking (editor.md):
 * a refusal or a wait. */
const dialog = computed(() => !!notice.value);
watch(
  () => notice.value?.seq,
  async (seq) => {
    if (seq === undefined) return;
    if (!notice.value?.focus) {
      // A refusal that arrives behind other work keeps its panel shut; a wait that is retold stays as it was.
      if (!props.waiting) open.value = false;
      return;
    }
    open.value = true;
    await nextTick();
    panel.value?.focus();
  },
  { immediate: true },
);

watch(
  () => lines.value.length,
  (count) => {
    if (count > 0) return;
    open.value = false;
    // Runs before the DOM update, so the focused element is still there to be asked about.
    if (root.value?.contains(document.activeElement)) void nextTick(() => emit("focus-editor"));
  },
);

function dismiss(): void {
  emit("dismiss");
  // Failures that still hold keep the item: focus stays on it rather than leaving with the button.
  void nextTick(() => button.value?.focus());
}

function onKeydown(event: KeyboardEvent): void {
  if (!open.value || event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  const fromDialog = dialog.value;
  open.value = false;
  if (fromDialog) emit("focus-editor");
  else button.value?.focus();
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
  <span v-if="lines.length" ref="root" class="save-failure-item" @focusout="onFocusout" @keydown="onKeydown">
    <button
      ref="button"
      type="button"
      class="save-failure strip-button"
      :title="lines.join('\n')"
      :aria-expanded="open"
      aria-controls="save-failure-panel"
      aria-describedby="save-failure-lines"
      data-testid="save-failure-toggle"
      @click="open = !open"
    >
      <span class="save-failure-dot" :class="{ pending: waiting && lines.length === 1 }" aria-hidden="true"></span>
      <span class="save-failure-first">
        <template v-if="lost.length">{{ LOST_BEFORE }}<bdi>{{ lost[0] }}</bdi>{{ LOST_AFTER }}</template>
        <template v-else-if="notice">{{ notice.line }}</template>
        <template v-else>{{ failures[0] }}</template>
      </span>
      <span class="save-failure-short">{{ lost.length ? "Changes lost" : waiting && lines.length === 1 ? "Still saving" : "Not saved" }}</span>
      <span v-if="more" class="save-failure-more">and {{ more }} more</span>
    </button>
    <span id="save-failure-lines" class="sr-only" data-testid="save-failure-lines">{{ lines.join("\n") }}</span>
    <!-- Focusable by pointer, so that selecting text keeps Esc working; a tab stop, with a name, while it
         overflows (#417). The name is the strip's own short form. -->
    <div
      v-show="open"
      ref="panel"
      id="save-failure-panel"
      class="save-failure-panel strip-panel"
      :tabindex="overflows && !dialog ? 0 : -1"
      :role="dialog ? 'dialog' : overflows ? 'group' : undefined"
      :aria-modal="dialog ? 'false' : undefined"
      :aria-labelledby="dialog ? 'switch-refused-line' : undefined"
      :aria-describedby="dialog ? 'switch-refused-guidance' : undefined"
      :aria-label="overflows && !dialog ? (lost.length ? 'Changes lost' : 'Not saved') : undefined"
      data-testid="save-failure-panel"
    >
      <p v-for="path in lost" :key="path">{{ LOST_BEFORE }}<bdi>{{ path }}</bdi>{{ LOST_AFTER }}</p>
      <button v-if="lost.length" type="button" class="save-failure-dismiss" data-testid="save-failure-dismiss" @click="dismiss">
        Dismiss
      </button>
      <template v-if="notice">
        <p id="switch-refused-line">{{ notice.line }}</p>
        <div id="switch-refused-guidance" class="save-failure-guidance">
          <p v-for="words in notice.words" :key="words">{{ words }}</p>
        </div>
        <button v-if="notice.button" type="button" class="save-failure-dismiss" data-testid="save-wait-stay" @click="emit('stay')">
          {{ notice.button }}
        </button>
      </template>
      <template v-for="(line, i) in failures" :key="i">
        <p>{{ line }}</p>
        <p v-if="i === 0 && system" class="save-failure-system" data-testid="save-failure-system">
          System message: <bdi>{{ system }}</bdi>
        </p>
      </template>
    </div>
  </span>
</template>

<style>
/* Crowded strip (index-state-copy.md): cut by ellipsis down to 14em; "and N more" is never cut. */
.statusbar .save-failure-item {
  display: flex;
  flex: 1000 1 14em;
  min-width: 0;
  max-width: max-content;
}
/* Padding cancelled by margin: a 24px target without growing the strip. */
.save-failure {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding-inline: 0;
  border: 0;
  background: none;
  font: inherit;
  color: var(--serat-text-primary);
  cursor: pointer;
}
.save-failure:hover,
.save-failure:focus-visible {
  text-decoration: underline;
}
.save-failure:focus-visible {
  outline: var(--serat-focus-ring);
  outline-offset: var(--serat-focus-ring-offset);
}
.save-failure-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--serat-accent-error);
}
.save-failure-dot.pending {
  background: var(--serat-unsaved-dot);
}
.save-failure-first {
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.save-failure-short {
  display: none;
  white-space: nowrap;
}
.save-failure-more {
  flex: none;
  white-space: nowrap;
}
.save-failure-panel {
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
.save-failure-panel p {
  margin: 0 0 8px;
}
.save-failure-panel .save-failure-system {
  margin-top: -4px; /* it belongs to the line above */
  color: var(--serat-text-secondary);
}
.save-failure-panel p:last-child {
  margin-bottom: 0;
}
.save-failure-dismiss {
  min-height: 24px;
  margin-bottom: 8px;
  padding: 2px 10px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: none;
  font: inherit;
  font-weight: 500;
  color: var(--serat-text-primary);
  cursor: pointer;
}
.save-failure-dismiss:last-child {
  margin-bottom: 0;
}
@media (max-width: 719px) {
  .statusbar .save-failure-item {
    flex: 0 0 auto; /* the short form is its own text */
  }
  .save-failure-first {
    display: none;
  }
  .save-failure-short {
    display: inline;
  }
}
</style>
