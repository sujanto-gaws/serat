// The side panes in a small window (components.md, "Three-pane layout"; editor.md "Responsive rules";
// NFR-USE-01, FR-NAV-04; ADR-0014, #412). Below its breakpoint a pane is out of the layout and shows over the
// editor only as a flyover. The CSS (style.css) does the collapsing; this holds which flyover is open. One ref,
// so there is never more than one.

import { nextTick, onBeforeUnmount, onMounted, ref, type Ref } from "vue";

export type PaneId = "tree" | "context";

/** `layout.breakpoint-compact` for the tree, `layout.breakpoint-narrow` for the context pane: "below" each. */
export const COLLAPSED: Record<PaneId, string> = { tree: "(max-width: 719px)", context: "(max-width: 959px)" };

export function usePaneFlyovers(
  pane: (id: PaneId) => HTMLElement | null,
  /** The window grew while this pane's flyover was up: the pane is to show docked. */
  docked?: (id: PaneId) => void,
): {
  flyover: Ref<PaneId | null>;
  collapsed: (id: PaneId) => boolean;
  show: (id: PaneId) => void;
  hide: (id?: PaneId) => void;
  keepFocused: (id: PaneId, event: FocusEvent) => void;
} {
  const flyover = ref<PaneId | null>(null);
  const watched: Array<() => void> = [];

  const collapsed = (id: PaneId): boolean => window.matchMedia?.(COLLAPSED[id]).matches === true;

  /** Which panes were collapsed when last heard from: it tells a shrink from every other loss of focus. */
  const was: Record<PaneId, boolean> = { tree: collapsed("tree"), context: collapsed("context") };

  /**
   * A pane's `focusout`. Chromium takes focus from a pane the window's shrinking has hidden before it reports
   * the media query, so by `change` there is nothing left to see. The pane comes back up, and the focus with it.
   */
  function keepFocused(id: PaneId, event: FocusEvent): void {
    if (event.relatedTarget || was[id] || !collapsed(id)) return;
    const at = event.target as HTMLElement;
    flyover.value = id;
    void nextTick(() => at.focus());
  }

  /** Does nothing where the pane is docked. */
  function show(id: PaneId): void {
    if (collapsed(id)) flyover.value = id;
  }

  function hide(id?: PaneId): void {
    if (id === undefined || flyover.value === id) flyover.value = null;
  }

  onMounted(() => {
    for (const id of ["tree", "context"] as const) {
      const query = window.matchMedia?.(COLLAPSED[id]);
      if (!query?.addEventListener) continue;
      const onChange = (event: MediaQueryListEvent): void => {
        was[id] = event.matches;
        // Grown back: the pane is docked again, and the next shrink must not bring it up by itself.
        if (!event.matches) {
          const up = flyover.value === id;
          hide(id);
          if (up) docked?.(id);
        }
        // Shrunk under the focus, in an engine that has not taken it yet: the pane stays up as its flyover.
        else if (pane(id)?.contains(document.activeElement)) flyover.value = id;
      };
      query.addEventListener("change", onChange);
      watched.push(() => query.removeEventListener("change", onChange));
    }
  });
  onBeforeUnmount(() => watched.forEach((stop) => stop()));

  return { flyover, collapsed, show, hide, keepFocused };
}
