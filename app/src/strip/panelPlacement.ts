// Where a panel opened from the status strip goes (index-state-copy.md, "The strip when crowded", Panels;
// NFR-USE-01, #407). The strip wraps, so its height and every button's place are known only after layout:
// the numbers are read here and handed to the `.strip-panel` rule in style.css as custom properties.

import { onBeforeUnmount, watch, type Ref } from "vue";

/** The least distance from the window's edges. */
const EDGE = 8;
/** Between the panel's bottom and the strip's top. */
const GAP = 6;

export function usePanelPlacement(
  open: () => boolean,
  button: Ref<HTMLElement | null>,
  panel: Ref<HTMLElement | null>,
): void {
  let observer: ResizeObserver | null = null;

  function place(): void {
    const box = panel.value;
    const strip = box?.closest(".statusbar");
    if (!box || !strip) return;
    const top = strip.getBoundingClientRect().top;
    box.style.setProperty("--panel-bottom", `${window.innerHeight - top + GAP}px`);
    box.style.setProperty("--panel-room", `${Math.max(0, top - GAP - EDGE)}px`);
    // The button can be gone while its panel stays (a count that fell to none): the panel stays where it was.
    if (!button.value) return;
    const rightmost = document.documentElement.clientWidth - box.offsetWidth - EDGE;
    const left = Math.max(EDGE, Math.min(button.value.getBoundingClientRect().left, rightmost));
    box.style.setProperty("--panel-left", `${left}px`);
  }

  function stop(): void {
    observer?.disconnect();
    observer = null;
    window.removeEventListener("resize", place);
  }

  watch(
    open,
    (is) => {
      stop();
      if (!is) return;
      place();
      window.addEventListener("resize", place);
      const strip = panel.value?.closest(".statusbar");
      if (strip && typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver(place);
        observer.observe(strip);
      }
    },
    { flush: "post" },
  );
  onBeforeUnmount(stop);
}
