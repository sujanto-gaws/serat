<!--
  The workspace with no vault open (docs/03-design/ui/screens/start-screen.md; tasks #151, #464;
  FR-VLT-01, NFR-USE-01, NFR-USE-02, US-01). It only renders and reports the two buttons.
-->
<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";

import { ANNOUNCE_DELAY_MS, escapeUntrusted } from "@/refused/refusedText";

import { CHECKING, type StartState } from "./startState";

const props = defineProps<{
  state: StartState;
  /** *Try again* is looking at the folder. */
  checking: boolean;
  /** The line under the buttons; empty until a press found nothing. */
  said: string;
}>();
const emit = defineEmits<{ open: []; retry: [] }>();

const retryButton = ref<HTMLButtonElement | null>(null);
const openButton = ref<HTMLButtonElement | null>(null);

/** Filled after the live region is there, or it is not read. */
const checkingSaid = ref("");
let announceTimer: ReturnType<typeof setTimeout> | null = null;
watch(
  () => props.state.kind === "checking",
  (waiting) => {
    if (announceTimer) clearTimeout(announceTimer);
    checkingSaid.value = "";
    if (waiting) announceTimer = setTimeout(() => (checkingSaid.value = CHECKING), ANNOUNCE_DELAY_MS);
  },
  { immediate: true },
);
onBeforeUnmount(() => {
  if (announceTimer) clearTimeout(announceTimer);
});

/** Focus starts on *Try again*, unless the person is already somewhere else. Only when the screen comes with
 * it: one that takes the place of `checking` takes no focus. */
onMounted(async () => {
  if (props.state.kind !== "left") return;
  await nextTick();
  if (document.activeElement === null || document.activeElement === document.body) retryButton.value?.focus();
});

// *Open vault…* is another element on the `left` screen: focus that was on it stays on it.
watch(
  () => props.state.kind,
  async () => {
    if (openButton.value === null || document.activeElement !== openButton.value) return;
    await nextTick();
    openButton.value?.focus();
  },
);
</script>

<template>
  <div class="no-vault" data-testid="no-vault">
    <template v-if="state.kind !== 'left'">
      <p v-if="state.kind === 'plain'">No vault open</p>
      <p v-else role="status" data-testid="vault-checking">{{ checkingSaid }}</p>
      <button ref="openButton" type="button" data-testid="no-vault-open" @click="emit('open')">Open vault…</button>
    </template>
    <div v-else class="vault-left" data-testid="vault-left">
      <h2 id="vault-left-heading">Your last vault was not opened</h2>
      <!-- Not cut: the drive and the folder have to be recognised (file-name rule of search-panel.md). -->
      <p id="vault-left-path" class="vault-left-path" data-testid="vault-left-path"><bdi>{{ escapeUntrusted(state.path) }}</bdi></p>
      <p id="vault-left-why">The folder is empty or cannot be found. If it is on a drive or a network share, connect it, then try again.</p>
      <div class="vault-left-buttons">
        <button
          ref="retryButton"
          type="button"
          class="primary"
          data-testid="vault-left-retry"
          aria-describedby="vault-left-heading vault-left-path vault-left-why"
          :aria-disabled="checking ? 'true' : undefined"
          @click="emit('retry')"
        >
          {{ checking ? "Checking…" : "Try again" }}
        </button>
        <button ref="openButton" type="button" data-testid="no-vault-open" @click="emit('open')">Open vault…</button>
      </div>
      <p class="vault-left-said" role="status" data-testid="vault-left-said">{{ said }}</p>
      <p class="vault-left-advice">
        If you moved your vault, choose it with Open vault…. Do not choose this folder while it is empty unless
        you want a new vault there: notes written into it are hidden when the drive is back.
      </p>
    </div>
  </div>
</template>

<style scoped>
/* `.no-vault` itself is the shell's (style.css): it centres this column. */
.vault-left {
  width: 100%;
  max-width: 36em;
  min-height: 0;
  overflow-y: auto;
  padding: 16px;
  text-align: left;
  font-family: var(--serat-font-ui);
  color: var(--serat-text-primary);
}
.vault-left h2 {
  margin: 0;
  font-size: var(--serat-type-ui-medium-size);
  line-height: var(--serat-type-ui-medium-line);
  font-weight: var(--serat-type-ui-medium-weight);
}
.vault-left p {
  margin: 12px 0 0;
}
.vault-left-path {
  font-family: var(--serat-font-mono);
  overflow-wrap: anywhere;
  user-select: text;
}
.vault-left-buttons {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 16px;
}
.vault-left button {
  min-height: 24px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  font-weight: var(--serat-type-ui-medium-weight);
  padding: 0.2rem 0.8rem;
  cursor: pointer;
}
.vault-left button:hover {
  border-color: var(--serat-accent-interactive-hover);
}
.vault-left button.primary {
  border-color: var(--serat-accent-interactive);
  background: var(--serat-accent-interactive);
  color: var(--serat-text-on-indigo);
}
.vault-left button.primary:hover {
  border-color: var(--serat-accent-interactive-hover);
  background: var(--serat-accent-interactive-hover);
}
.vault-left .vault-left-advice {
  font-size: var(--serat-type-small-size);
  line-height: var(--serat-type-small-line);
  color: var(--serat-text-secondary);
}
</style>
