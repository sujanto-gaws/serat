// The extraction fact is wired from `index://status` into the strip (#261; FR-BIN-07..10, NFR-USE-03).

import { mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => new Promise(() => {})),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => new Promise(() => {})),
}));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");

beforeEach(() => {
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe("App status strip: extraction", () => {
  it("shows the fact from the status event beside the index state, and drops it when on", async () => {
    const { listen } = await import("@tauri-apps/api/event");
    const handlers = new Map<string, (e: { payload: unknown }) => void>();
    vi.mocked(listen).mockImplementation(((name: string, h: (e: { payload: unknown }) => void) => {
      handlers.set(name, h);
      return Promise.resolve(() => undefined);
    }) as never);
    const wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
    await new Promise((r) => setTimeout(r, 0));
    const send = async (extraction: unknown) => {
      handlers.get("index://status")!({ payload: { vault_id: "A", state: { kind: "ready", note_count: 1 }, extraction } });
      await wrapper.vm.$nextTick();
    };
    await send({ state: "unavailable", reason: "workers_missing" });
    const toggle = wrapper.find('footer.statusbar [data-testid="extraction-toggle"]');
    expect(toggle.text()).toContain("the document readers are not installed");
    await send({ state: "on" });
    expect(wrapper.find('[data-testid="extraction-toggle"]').exists()).toBe(false);
    wrapper.unmount();
  });
});
