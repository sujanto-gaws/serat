<!--
  The notes Serat could not read, inside the panel of `RefusedNames.vue` (unread-notes.md, "The panel"; #402,
  US-05, NFR-USE-01). Paths are untrusted text.
-->
<script setup lang="ts">
import { computed } from "vue";

import type { UnreadNotesList } from "@/ipc/generated/UnreadNotesList";
import { escapeUntrusted } from "@/refused/refusedText";
import { unreadReason, unreadSentence } from "@/refused/unreadText";
import { UNREAD_PAGE } from "@/refused/useUnreadNotes";

const props = defineProps<{
  page: UnreadNotesList | null;
  offset: number;
  failed: boolean;
  /** `Notes are not counted yet.` stands in place of the rows. */
  uncounted: boolean;
  /** Names are in the panel too, so the section has a heading. */
  headed: boolean;
}>();
const emit = defineEmits<{ open: [path: string]; fetch: [offset: number] }>();

const sentence = computed(() => (props.page && props.page.total > 0 ? unreadSentence(props.page.total) : ""));
const range = computed(() => {
  const p = props.page;
  if (!p || p.total <= UNREAD_PAGE) return "";
  return `Showing ${props.offset + 1}–${props.offset + p.entries.length} of ${p.total}`;
});
</script>

<template>
  <section class="unread-section" data-testid="unread-section">
    <h3 v-if="headed">Not read</h3>
    <span role="status" aria-live="polite" aria-atomic="true" class="sr-only" data-testid="unread-live">{{
      uncounted ? "Notes are not counted yet." : failed ? "Couldn't load the list." : sentence
    }}</span>
    <p v-if="uncounted" id="unread-sentence" class="refused-secondary" data-testid="unread-uncounted">Notes are not counted yet.</p>
    <template v-else>
      <div v-if="failed" class="unread-failed">
        <p class="refused-secondary" data-testid="unread-failed">Couldn't load the list.</p>
        <button type="button" class="unread-button" data-testid="unread-retry" @click="emit('fetch', offset)">Retry</button>
      </div>
      <template v-if="page && page.total > 0">
        <p id="unread-sentence" class="refused-secondary" data-testid="unread-sentence">{{ sentence }}</p>
        <ul role="list" aria-label="Notes Serat could not read" class="unread-rows">
          <li v-for="note in page.entries" :key="note.path" class="refused-row" data-testid="unread-row">
            <span class="refused-path" data-testid="unread-path">{{ escapeUntrusted(note.path) }}</span>
            <span class="refused-secondary refused-reason" data-testid="unread-reason">{{ unreadReason(note.reason).words }}</span>
            <button
              v-if="unreadReason(note.reason).open"
              type="button"
              class="unread-button"
              data-testid="unread-open"
              :aria-label="`Open ${escapeUntrusted(note.path)}`"
              @click="emit('open', note.path)"
            >
              Open
            </button>
          </li>
        </ul>
        <div v-if="range" class="unread-pager">
          <button type="button" class="unread-button" data-testid="unread-prev" :disabled="offset === 0" @click="emit('fetch', offset - UNREAD_PAGE)">
            Previous
          </button>
          <span class="refused-secondary" data-testid="unread-range">{{ range }}</span>
          <button
            type="button"
            class="unread-button"
            data-testid="unread-next"
            :disabled="offset + page.entries.length >= page.total"
            @click="emit('fetch', offset + UNREAD_PAGE)"
          >
            Next
          </button>
        </div>
        <p class="refused-secondary">A note leaves this list when Serat has read it.</p>
      </template>
    </template>
  </section>
</template>

<style scoped>
.unread-section {
  flex-shrink: 0;
}
.unread-section h3 {
  margin: 6px 0 0;
  font-size: 13px;
  font-weight: 500;
}
.unread-rows {
  list-style: none;
  margin: 0;
  padding: 0;
}
/* A row paints nothing outside itself (`content-visibility`), so it has room for its button's focus ring. */
.unread-rows li {
  margin-inline: -4px;
  padding-inline: 4px;
}
.unread-button {
  align-self: flex-start;
  min-width: 24px;
  min-height: 24px;
  padding: 2px 10px;
  border: 1px solid var(--serat-border-hairline);
  border-radius: var(--serat-radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
}
.unread-button:disabled {
  color: var(--serat-text-tertiary);
  cursor: default;
}
.unread-pager {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
</style>
