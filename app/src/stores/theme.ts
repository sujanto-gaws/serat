// The colour theme mode (theming study task 5; NFR-USE-03, US-38; owner D4: System is the default).
//
// The one writer of `data-theme` on the root. `light`/`dark` set it; `system` REMOVES it, so the
// `prefers-color-scheme` block in styles/tokens.css decides and an OS change needs no code here.
// `dark` (the CodeMirror `darkTheme` facet) is the only derived state that follows the OS listener.
//
// Ordering at boot (theming study §2.3). `get_ui_settings` is IPC, so the attribute CANNOT precede the
// first frame without holding the mount (NFR-PRF-01). The first frame is covered without script: the
// stylesheet's media query (System), and the native window theme serat-app sets (forced Light/Dark:
// before the window is shown on Windows and macOS; on Linux only after it is built, best effort). App.vue hydrates this store from the same
// `get_ui_settings` call as the rest of the UI settings, after scheduling the paint mark; from then on
// the attribute is authoritative.
import { defineStore } from "pinia";
import { computed, ref } from "vue";

import { setUiTheme } from "@/ipc/client";
import type { ThemeSetting } from "@/ipc/generated/ThemeSetting";

export const THEME_LABELS: Record<ThemeSetting, string> = { system: "System", light: "Light", dark: "Dark" };

/** How long to wait for the media query to move after a switch to System before taking it as it is. */
const SETTLE_MS = 250;

export const NEXT_THEME: Record<ThemeSetting, ThemeSetting> = { system: "light", light: "dark", dark: "system" };

function applyAttribute(mode: ThemeSetting): void {
  const root = document.documentElement;
  if (mode === "system") delete root.dataset.theme;
  else root.dataset.theme = mode;
}

export const useThemeStore = defineStore("theme", () => {
  const mode = ref<ThemeSetting>("system");
  const systemDark = ref(false);
  const dark = computed(() => mode.value === "dark" || (mode.value === "system" && systemDark.value));

  /** A choice made before `get_ui_settings` answers wins over the stored value. */
  let chosen = false;
  /** Writes are chained: two quick switches must reach the settings file in the order made. */
  let writes: Promise<void> = Promise.resolve();

  function hydrate(stored: ThemeSetting | undefined): void {
    if (chosen) return;
    mode.value = stored ?? "system";
    applyAttribute(mode.value);
  }

  /** Applies at once; rejects when the preference could not be stored. */
  function setMode(next: ThemeSetting): Promise<void> {
    chosen = true;
    mode.value = next;
    applyAttribute(next);
    const write = writes.then(() => setUiTheme({ theme: next }));
    writes = write.catch(() => undefined);
    return write;
  }

  const cycle = (): Promise<void> => setMode(NEXT_THEME[mode.value]);

  /** Follows the OS colour scheme; returns the unsubscribe. */
  function watchSystem(): () => void {
    const query = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!query) return () => undefined;
    systemDark.value = query.matches;
    const onChange = (event: MediaQueryListEvent): void => void (systemDark.value = event.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }

  /**
   * Resolves once the media query can be trusted after a switch to System: while a forced native theme is
   * being lifted it still reports that theme. The next `change`, or `SETTLE_MS` when none is due.
   * Call after `watchSystem`, so its listener has run first.
   */
  function systemSettled(): Promise<void> {
    const query = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!query) return Promise.resolve();
    return new Promise((resolve) => {
      const done = (): void => {
        clearTimeout(timer);
        query.removeEventListener("change", done);
        resolve();
      };
      const timer = setTimeout(done, SETTLE_MS);
      query.addEventListener("change", done);
    });
  }

  return { mode, dark, hydrate, setMode, cycle, watchSystem, systemSettled };
});
