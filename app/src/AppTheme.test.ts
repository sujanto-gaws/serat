// #254 (NFR-USE-03, NFR-USE-01, US-38): the theme mode switch, through the real App.
import { EditorView } from "@codemirror/view";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ThemeSetting } from "@/ipc/generated/ThemeSetting";

const ipc = vi.hoisted(() => ({
  settings: null as null | ((value: unknown) => void),
  saved: [] as string[],
  fail: false,
  /** When set, `set_ui_theme` stays in flight until the test calls the pushed resolver. */
  hold: null as null | Array<() => void>,
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, args?: { args?: { theme?: string } }) => {
    if (cmd === "get_ui_settings") return new Promise((resolve) => (ipc.settings = resolve));
    if (cmd === "set_ui_theme") {
      ipc.saved.push(args?.args?.theme ?? "");
      if (ipc.hold) return new Promise<void>((resolve) => ipc.hold!.push(resolve));
      return ipc.fail ? Promise.reject(new Error("disk")) : Promise.resolve();
    }
    return new Promise(() => {});
  }),
  Channel: class {
    onmessage: ((m: unknown) => void) | null = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => new Promise(() => {})) }));
const paint = vi.fn(() => new Promise<number | null>(() => {}));
vi.mock("@/startup", () => ({ schedulePaintMark: () => paint(), hydrateBuffer: () => new Promise(() => {}) }));

const { default: App } = await import("./App.vue");

enableAutoUnmount(afterEach);

/** jsdom has no matchMedia. */
function stubMedia(dark: boolean) {
  const listeners = new Set<(event: { matches: boolean }) => void>();
  window.matchMedia = vi.fn((media: string) => ({
    media,
    matches: media === "(prefers-color-scheme: dark)" && dark,
    addEventListener: (_: string, l: (event: { matches: boolean }) => void) => listeners.add(l),
    removeEventListener: (_: string, l: (event: { matches: boolean }) => void) => listeners.delete(l),
  })) as unknown as typeof window.matchMedia;
  return { listeners, flip: (matches: boolean) => listeners.forEach((l) => l({ matches })) };
}

const attr = () => document.documentElement.getAttribute("data-theme");

async function open(stored?: ThemeSetting) {
  const wrapper = mount(App, { attachTo: document.body, global: { plugins: [createPinia()] } });
  if (stored) {
    ipc.settings?.({ live_preview: true, keybindings: [], theme: stored });
    await flushPromises();
  }
  const button = wrapper.get('[data-testid="theme-switch"]');
  const editorDark = () => {
    const content = wrapper.get(".cm-editor-host").element.shadowRoot!.querySelector<HTMLElement>(".cm-content")!;
    return EditorView.findFromDOM(content)!.state.facet(EditorView.darkTheme);
  };
  return { wrapper, button, editorDark };
}

beforeEach(() => {
  window.__SERAT_BOOT__ = { vault: "/vault", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  ipc.settings = null;
  ipc.saved = [];
  ipc.fail = false;
  ipc.hold = null;
  document.documentElement.removeAttribute("data-theme");
  paint.mockClear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  delete (window as { matchMedia?: unknown }).matchMedia;
});

describe("theme mode switch", () => {
  it.each([
    ["system", null],
    ["light", "light"],
    ["dark", "dark"],
  ] as const)("hydrates a stored %s", async (stored, expected) => {
    stubMedia(false);
    document.documentElement.setAttribute("data-theme", "stale");
    const { wrapper, button } = await open(stored);
    expect(attr()).toBe(expected);
    expect(button.text()).toBe(
      { system: "Theme: System (light)", light: "Theme: Light", dark: "Theme: Dark" }[stored],
    );
    expect(wrapper.get('[data-testid="theme-live"]').text()).toBe("");
    expect(ipc.saved).toEqual([]);
  });

  it("asks for the settings after the paint mark is scheduled, and leaves the root alone until they answer", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockClear();
    await open();
    const asked = vi.mocked(invoke).mock.calls.findIndex(([cmd]) => cmd === "get_ui_settings");
    expect(asked).toBeGreaterThanOrEqual(0);
    expect(paint.mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(invoke).mock.invocationCallOrder[asked]);
    expect(attr()).toBeNull();
  });

  it("cycles System, Light, Dark from the strip and stores each choice", async () => {
    stubMedia(false);
    const { button, editorDark } = await open("system");
    const seen: Array<[string | null, boolean]> = [];
    for (let i = 0; i < 3; i++) {
      await button.trigger("click");
      await flushPromises();
      seen.push([attr(), editorDark()]);
    }
    expect(seen).toEqual([
      ["light", false],
      ["dark", true],
      [null, false],
    ]);
    expect(ipc.saved).toEqual(["light", "dark", "system"]);
  });

  it("names the next mode, sits last, and announces user changes only", async () => {
    const media = stubMedia(false);
    const { wrapper, button } = await open("system");
    const live = () => wrapper.get('[data-testid="theme-live"]').text();
    const named = () => [button.attributes("aria-label"), button.attributes("title")];
    expect(named()).toEqual(Array(2).fill("Theme: System (light). Switch to Light"));
    media.flip(true);
    await flushPromises();
    expect(named()).toEqual(Array(2).fill("Theme: System (dark). Switch to Light"));
    expect(live()).toBe("");
    expect(wrapper.get("footer").element.lastElementChild).toBe(button.element);

    const after: Array<[string, string]> = [];
    for (let i = 0; i < 3; i++) {
      await button.trigger("click");
      await flushPromises();
      if (i === 2) await vi.waitFor(() => expect(live()).not.toBe("Theme: Dark"));
      after.push([button.attributes("aria-label")!, live()]);
    }
    expect(after).toEqual([
      ["Theme: Light. Switch to Dark", "Theme: Light"],
      ["Theme: Dark. Switch to System", "Theme: Dark"],
      ["Theme: System (dark). Switch to Light", "Theme: System (dark)"],
    ]);
  });

  it("announces System only once the lifted native theme has left the media query", async () => {
    const media = stubMedia(true); // the forced Dark still drives the query, on a light OS
    const { wrapper, button } = await open("dark");
    const live = () => wrapper.get('[data-testid="theme-live"]').text();
    await button.trigger("click");
    await flushPromises();
    expect(live()).toBe("");
    media.flip(false);
    await flushPromises();
    expect(live()).toBe("Theme: System (light)");
  });

  it("keeps a choice made before the settings answer", async () => {
    const { button } = await open();
    await button.trigger("click");
    ipc.settings?.({ live_preview: true, keybindings: [], theme: "dark" });
    await flushPromises();
    expect(attr()).toBe("light");
  });

  it("applies the choice and says so when it cannot be stored", async () => {
    ipc.fail = true;
    const { wrapper, button } = await open("system");
    await button.trigger("click");
    await flushPromises();
    expect(attr()).toBe("light");
    expect(wrapper.get(".marks").text()).toContain("theme not saved");
  });

  it("drops the not-saved notice after a later successful save", async () => {
    ipc.fail = true;
    const { wrapper, button } = await open("system");
    await button.trigger("click");
    await flushPromises();
    ipc.fail = false;
    await button.trigger("click");
    await flushPromises();
    expect(wrapper.get(".marks").text()).not.toContain("theme not saved");
  });

  it("writes two quick switches in order, the second only after the first", async () => {
    ipc.hold = [];
    const { button } = await open("system");
    await button.trigger("click");
    await button.trigger("click");
    await flushPromises();
    expect(ipc.saved).toEqual(["light"]);
    ipc.hold[0]();
    await flushPromises();
    expect(ipc.saved).toEqual(["light", "dark"]);
  });

  it("is in the command palette with no default chord", async () => {
    const { wrapper } = await open("system");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, cancelable: true }));
    await flushPromises();
    const palette = wrapper.findComponent({ name: "CommandPalette" });
    const registry = palette.props("registry");
    expect(registry.list().find((c: { id: string }) => c.id === "theme.cycle")?.name).toBe(
      "Theme: System / Light / Dark",
    );
    expect(registry.effectiveBinding("theme.cycle")).toBeFalsy();
    await registry.execute("theme.cycle", null);
    expect(attr()).toBe("light");
  });

  it("in System follows the OS listener without setting the attribute, and unsubscribes", async () => {
    const media = stubMedia(true);
    const { wrapper, editorDark } = await open("system");
    expect(editorDark()).toBe(true);
    media.flip(false);
    await flushPromises();
    expect(editorDark()).toBe(false);
    expect(attr()).toBeNull();
    wrapper.unmount();
    expect(media.listeners.size).toBe(0);
  });

  it("a forced theme ignores the OS listener", async () => {
    const media = stubMedia(false);
    const { editorDark } = await open("light");
    media.flip(true);
    await flushPromises();
    expect(editorDark()).toBe(false);
    expect(attr()).toBe("light");
  });
});
