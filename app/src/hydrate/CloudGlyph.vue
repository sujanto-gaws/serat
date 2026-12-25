<script setup lang="ts">
import { CLOUD_PATH } from "./notLocalText";
</script>

<!--
  The online-only mark (online-only-files.md, "The mark"): 16px everywhere. The drawing is decorative; the
  row, option or button it sits in carries the words, and the wrapper gives the tooltip.
-->
<template>
  <span class="serat-cloud" title="Stored online only">
    <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" focusable="false">
      <path
        :d="CLOUD_PATH"
        fill="none"
        stroke="currentColor"
        stroke-width="1.3"
        stroke-linejoin="round"
      />
    </svg>
  </span>
</template>

<style scoped>
.serat-cloud {
  display: inline-flex;
  flex: none;
  vertical-align: middle;
  color: var(--serat-text-secondary);
}
</style>
