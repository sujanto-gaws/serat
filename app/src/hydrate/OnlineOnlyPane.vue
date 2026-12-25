<!--
  Stands in the editor's place for a file stored online only (ADR-0018 brief C and Amendment 1;
  FR-VLT-12, US-43, NFR-USE-01). It only renders `useHydrationStore` and reports the two buttons:
  the host decides what a finished download opens.
-->
<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";

import { escapeUntrusted } from "@/refused/refusedText";
import type { OnlineOnlyState } from "@/stores/hydration";
import CloudGlyph from "./CloudGlyph.vue";
import { formatBytes } from "./notLocalText";

const props = defineProps<{ state: OnlineOnlyState }>();
const emit = defineEmits<{ download: [path: string]; cancel: [] }>();

const PHASE_TEXT = {
  online: "Stored online only",
  downloading: "Downloading…",
  failed: "Couldn't download this file. Check your connection, then try again.",
  missing: "This file is no longer on disk.",
  error: "This file couldn't be opened.",
} as const;

const name = computed(() => escapeUntrusted(props.state.path.slice(props.state.path.lastIndexOf("/") + 1)));
/** A value only once bytes have arrived and the size is known; otherwise the bar is indeterminate. */
const value = computed(() =>
  props.state.bytes > 0 && props.state.total ? Math.min(props.state.bytes, props.state.total) : undefined,
);
const amount = computed(() => {
  const { bytes, total } = props.state;
  if (bytes <= 0) return total ? `${formatBytes(total)} to download` : "";
  return total ? `${formatBytes(bytes)} of ${formatBytes(total)}` : `${formatBytes(bytes)} downloaded`;
});

const root = ref<HTMLElement | null>(null);
const action = ref<HTMLButtonElement | null>(null);

/** Set by Cancel: a click need not have focused the button (WebKit), and focus still goes to Download. */
let cancelled = false;
function cancel(): void {
  cancelled = true;
  emit("cancel");
}
function onEscape(event: KeyboardEvent): void {
  if (props.state.phase !== "downloading") return;
  event.preventDefault();
  event.stopPropagation();
  cancel();
}
// Runs before the DOM changes, so a focused Cancel is still there to be seen. Arrival moves no focus: the
// pane goes away without its phase changing (ADR-0018 Amendment 1).
watch(
  () => props.state.phase,
  async (phase, before) => {
    // Download or Retry pressed: its button goes, so the pane takes focus and Esc can cancel.
    if (phase === "downloading") {
      if (!root.value?.contains(document.activeElement)) return;
      await nextTick();
      root.value?.focus();
      return;
    }
    if (before !== "downloading") return;
    const keep = !!root.value?.contains(document.activeElement) || (cancelled && document.activeElement === document.body);
    cancelled = false;
    if (!keep) return;
    await nextTick();
    (action.value ?? root.value)?.focus();
  },
);

defineExpose({ focus: () => root.value?.focus() });
</script>

<template>
  <section
    ref="root"
    class="online-only"
    tabindex="-1"
    aria-labelledby="online-only-name"
    data-testid="online-only"
    @keydown.esc="onEscape"
  >
    <p id="online-only-name" class="online-only-name" data-testid="online-only-name"><CloudGlyph /> {{ name }}</p>
    <p class="online-only-text" role="status" data-testid="online-only-text">{{ PHASE_TEXT[state.phase] }}</p>
    <template v-if="state.phase === 'downloading'">
      <progress
        class="online-only-bar"
        aria-label="Download progress"
        :value="value"
        :max="state.total ?? undefined"
        :aria-valuetext="amount || undefined"
        data-testid="online-only-progress"
      ></progress>
      <p v-if="amount" class="online-only-text" data-testid="online-only-amount">{{ amount }}</p>
      <button type="button" data-testid="online-only-cancel" @click="cancel">Cancel</button>
      <p class="online-only-text online-only-note">
        Cancel stops Serat waiting. Your sync app may still finish the download.
      </p>
    </template>
    <button
      v-else-if="state.phase !== 'missing'"
      ref="action"
      type="button"
      data-testid="online-only-download"
      @click="emit('download', state.path)"
    >
      {{ state.phase === "online" ? "Download" : "Retry" }}
    </button>
  </section>
</template>

<style scoped>
.online-only {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 2rem;
  max-width: 360px;
  margin-inline: auto;
  box-sizing: content-box;
  text-align: center;
  color: var(--serat-text-primary);
}
.online-only-name {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.online-only-text {
  margin: 0;
  color: var(--serat-text-secondary);
}
.online-only-note {
  font-size: 0.85rem;
}
.online-only-bar {
  width: min(320px, 100%);
  accent-color: var(--serat-accent-interactive);
}
button {
  min-height: 24px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  padding: 0.2rem 0.8rem;
  cursor: pointer;
}
@media (max-width: 719px) {
  .online-only {
    padding: 1rem;
  }
}
</style>
