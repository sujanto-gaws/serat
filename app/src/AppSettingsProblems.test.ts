// BootInfo's settings problems reach the App's status strip (NFR-USE-03, task #263).

import { mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => new Promise(() => {})),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");

afterEach(() => {
  delete window.__SERAT_BOOT__;
  document.body.innerHTML = "";
});

describe("App: settings problems", () => {
  it("shows the strip line from BootInfo", () => {
    window.__SERAT_BOOT__ = {
      vault: null,
      open: null,
      exit_after_ready: false,
      settings_problems: [{ key: "ui.theme", found: "3", replaced_with: "system" }],
    };
    const wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
    expect(wrapper.find('.statusbar [data-testid="settings-problems"]').text()).toBe(
      "Settings: 1 value was invalid and replaced",
    );
    wrapper.unmount();
  });
});
