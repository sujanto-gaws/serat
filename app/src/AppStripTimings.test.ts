// NFR-PRF-01, NFR-USE-01 (#407; index-state-copy.md, "Developer timings move to the index state's `title`",
// acceptance case 10): in the title, never in the strip's visible text, a live region or a description.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import App from "@/App.vue";
import { useVaultStore } from "@/stores/vault";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(() => new Promise(() => {})), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;
beforeEach(async () => {
  // With no vault the strip has no index state (#479).
  window.__SERAT_BOOT__ = { vault: "/a", vault_id: "A", open: null, exit_after_ready: false } as never;
  const pinia = createPinia();
  setActivePinia(pinia);
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  await flushPromises();
});
afterEach(() => wrapper.unmount());

const item = () => wrapper.get('[data-testid="index-state"]');
const elsewhere = () =>
  [wrapper.get(".statusbar").text(), ...wrapper.findAll('[role="status"], [aria-live]').map((n) => n.text())].join("\n");

describe("the developer timings", () => {
  it("are in the index state's title, under its own text, and a later message leaves them", async () => {
    store.setPaintLine("painted 12.5 ms");
    store.setUsableLine("usable 20.0 ms");
    store.setMark("link: b.md");
    await flushPromises();
    expect(item().attributes("title")).toBe(`${store.indexStatusText}\npainted 12.5 ms\nusable 20.0 ms`);
    expect(elsewhere()).not.toMatch(/painted|usable/);
  });

  it("are not in the description, which is always set", async () => {
    store.setPaintLine("paint mark failed after 1 attempt: {}");
    await flushPromises();
    expect(item().attributes("aria-describedby")).toBe("index-state-detail");
    expect(wrapper.get("#index-state-detail").text()).toBe(store.indexStatusText);
    // It repeats the item's own text, so it must not be read on its own.
    expect(wrapper.get("#index-state-detail").attributes("hidden")).toBeDefined();
    expect(elsewhere()).not.toContain("paint mark");
  });
});
