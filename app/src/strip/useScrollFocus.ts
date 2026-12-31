// A panel that scrolls must be reachable by keyboard (NFR-USE-01, #417): it is a tab stop, with a name, while
// its content overflows it, and only then. Overflow depends on the room above the strip and on the content, so
// both the box and what is in it are watched.

import { onBeforeUnmount, ref, watch, type Ref } from "vue";

export function useScrollFocus(panel: Ref<HTMLElement | null>): Ref<boolean> {
  const overflows = ref(false);
  let resizes: ResizeObserver | null = null;
  let changes: MutationObserver | null = null;

  function stop(): void {
    resizes?.disconnect();
    changes?.disconnect();
    resizes = changes = null;
  }

  watch(
    panel,
    (box) => {
      stop();
      overflows.value = false;
      if (!box) return;
      const measure = (): void => {
        overflows.value = box.scrollHeight > box.clientHeight;
      };
      // Observing a box twice changes nothing, so a change in the content only adds what is new.
      const observe = (): void => {
        resizes?.observe(box);
        for (const child of Array.from(box.children)) resizes?.observe(child);
      };
      if (typeof ResizeObserver !== "undefined") resizes = new ResizeObserver(measure);
      changes = new MutationObserver(() => {
        observe();
        measure();
      });
      changes.observe(box, { childList: true, subtree: true, characterData: true });
      observe();
      measure();
    },
    { flush: "post" },
  );
  onBeforeUnmount(stop);
  return overflows;
}
