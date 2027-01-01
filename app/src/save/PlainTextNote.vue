<!-- A note shown as plain text (ui/screens/editor.md, "A note shown as plain text"; #398; NFR-REL-01, FR-EDT-02,
     NFR-USE-01): a quiet fact of the status strip with no action, said once for each note shown. -->
<script setup lang="ts">
import { nextTick, ref, watch } from "vue";

const props = defineProps<{
  shown: boolean;
  /** Counts the notes the editor has shown. */
  opening: number;
}>();

const SENTENCE = "this note is shown as plain text; typing and saving work";
const SPOKEN = "This note is shown as plain text. Typing and saving work.";

/** Kept while the note is, so that a recovery and a second failure say nothing again. */
const said = ref("");

watch(
  () => props.opening,
  () => (said.value = ""),
);
watch(
  () => [props.shown, props.opening],
  () =>
    // After the clearing has been drawn: the same sentence set again in one go would not be read.
    void nextTick(() => {
      if (props.shown) said.value = SPOKEN;
    }),
  { immediate: true },
);
</script>

<template>
  <span v-if="shown" class="plain-text-note" :title="SENTENCE" data-testid="plain-text-note"
    ><span class="wide">{{ SENTENCE }}</span><span class="narrow">plain text</span></span
  >
  <span class="sr-only" role="status" aria-atomic="true" data-testid="plain-text-live">{{ said }}</span>
</template>

<style scoped>
.plain-text-note {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--serat-text-secondary);
}
.narrow {
  display: none;
}
/* layout.breakpoint-compact */
@media (max-width: 719px) {
  .wide {
    display: none;
  }
  .narrow {
    display: inline;
  }
}
</style>
