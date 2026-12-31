<!--
  Settings values replaced at load (index-state-copy.md "Settings problems"; NFR-USE-03,
  US-29, US-38, task #263). One strip line, a disclosure listing key, what was found and the replacement, and a
  dismiss button for the session. Keys and values are untrusted: rendered as text.
-->
<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from "vue";

import type { SettingsProblem } from "@/ipc/generated/SettingsProblem";
import { escapeUntrusted } from "@/refused/refusedText";
import { usePanelPlacement } from "@/strip/panelPlacement";
import { useScrollFocus } from "@/strip/useScrollFocus";

const props = defineProps<{ problems: SettingsProblem[] }>();
const emit = defineEmits<{
  /** The notice was dismissed and its buttons are gone: the host picks where focus goes. */
  "focus-fallback": [];
}>();

const open = ref(false);
const dismissed = ref(false);
const toggleButton = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
usePanelPlacement(() => open.value, toggleButton, panel);
const overflows = useScrollFocus(panel);
/** Written after mount, so the live region exists before its text does. */
const announcement = ref("");

const text = computed(() => {
  const n = props.problems.length;
  if (n === 0) return null;
  if (props.problems.some((p) => p.key === "")) return "Settings: the file could not be used, so defaults are in effect";
  return n === 1 ? "Settings: 1 value was invalid and replaced" : `Settings: ${n} values were invalid and replaced`;
});

onMounted(async () => {
  await nextTick();
  announcement.value = text.value ?? "";
});

function dismiss(): void {
  open.value = false; // the panel goes with the notice, and with it what placed it
  dismissed.value = true;
  announcement.value = "";
  emit("focus-fallback");
}

function onEscape(event: KeyboardEvent): void {
  if (!open.value) return;
  event.preventDefault();
  event.stopPropagation();
  open.value = false;
  toggleButton.value?.focus();
}

function onFocusout(event: FocusEvent): void {
  const next = event.relatedTarget as Node | null;
  if (next && !(event.currentTarget as Node).contains(next)) open.value = false;
}
</script>

<template>
  <span class="settings-notice" @keydown.esc="onEscape" @focusout="onFocusout">
    <span role="status" aria-live="polite" class="sr-only" data-testid="settings-live">{{ announcement }}</span>
    <template v-if="text !== null && !dismissed">
      <button
        ref="toggleButton"
        type="button"
        class="settings-line strip-button"
        id="settings-toggle"
        :aria-expanded="open"
        data-testid="settings-problems"
        @click="open = !open"
      >
        {{ text }}
      </button>
      <button type="button" class="settings-dismiss strip-button" aria-label="Dismiss settings notice" data-testid="settings-dismiss" @click="dismiss">
        &times;
      </button>
      <div
        v-if="open"
        ref="panel"
        class="settings-panel strip-panel"
        data-testid="settings-panel"
        :tabindex="overflows ? 0 : undefined"
        :role="overflows ? 'group' : undefined"
        :aria-labelledby="overflows ? 'settings-toggle' : undefined"
      >
        <ul>
          <li v-for="(problem, i) in problems" :key="i">
            <code>{{ problem.key === "" ? "settings file" : escapeUntrusted(problem.key) }}</code
            >: <code>{{ escapeUntrusted(problem.found) }}</code> → {{ escapeUntrusted(problem.replaced_with) }}
          </li>
        </ul>
        <p>
          Changing a setting, opening another vault or starting on a different note rewrites the settings file with the
          values in use. Serat keeps a copy of the old file beside it, as settings.toml.bad, when it can read it.
        </p>
      </div>
    </template>
  </span>
</template>

<style>
.settings-notice button {
  border: 0;
  background: none;
  padding: 0;
  font: inherit;
  color: var(--serat-text-secondary);
  cursor: pointer;
}
.settings-notice button:hover,
.settings-notice button:focus-visible {
  color: var(--serat-text-primary);
  text-decoration: underline;
}
.settings-panel {
  width: max-content;
  max-width: min(440px, 90vw);
  --panel-cap: 50vh;
  padding: 10px 12px;
  overflow-wrap: anywhere;
  user-select: text;
  background: var(--serat-surface-overlay);
  color: var(--serat-text-primary);
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-md);
  box-shadow: var(--serat-elevation-overlay);
}
.settings-panel ul {
  list-style: none;
  margin: 0;
  padding: 0;
}
.settings-panel p {
  margin: 6px 0 0;
  color: var(--serat-text-secondary);
}
</style>
