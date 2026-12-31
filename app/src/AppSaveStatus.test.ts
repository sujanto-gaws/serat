// Task #374 (NFR-REL-01, US-07; editor.md "Saving and the status strip"): a save that succeeds says nothing,
// one that fails is on the strip and spoken once until the text is safe.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => new Promise(() => {})),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { useVaultStore } = await import("@/stores/vault");

import type { IpcError } from "@/ipc/generated/IpcError";

const SAID = "Not saved. The status bar says why.";
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;

const emit = async (name: string, value: unknown) => {
  wrapper.findComponent(CodeMirrorEditor).vm.$emit(name as never, value as never);
  await flushPromises();
};
const outcome = (value: object) => emit("save-outcome", value);
const saved = () => outcome({ kind: "saved", written: { path: "a.md", hash: "h1", mtime_ms: 0, bytes: 12 } });
const io = (message = "busy") => outcome({ kind: "rejected", error: { kind: "io", message } });
const marks = () => wrapper.find(".marks").text();
/** The panel: the only place that carries the system's message. */
const panel = () => {
  const found = wrapper.find('[data-testid="save-failure-panel"]');
  return found.exists() ? found.text() : "";
};
const failure = () => {
  const lines = wrapper.find('[data-testid="save-failure-lines"]');
  return lines.exists() ? lines.text() : "";
};
const live = () => wrapper.find('[data-testid="save-failure-live"]');

beforeEach(async () => {
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "v1", open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] } });
  store = useVaultStore(pinia);
  await flushPromises();
  store.setMark("");
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
});

describe("the status strip and a save", () => {
  it("says nothing of one that succeeds", async () => {
    await saved();
    expect(marks()).toBe("");
    expect(failure()).toBe("");
    expect(live().text()).toBe("");
    expect(store.baseHash).toBe("h1");
  });

  it.each([
    ["an I/O failure", () => io()],
    ["a refusal", () => outcome({ kind: "refused", error: { kind: "line_endings_would_fuse", path: "a.md" } })],
    ["a stale base", () => outcome({ kind: "stale", error: { kind: "stale_hash", path: "a.md", current_hash: "x" } })],
  ])("takes down %s once a save succeeds, and leaves another message", async (_name, fail) => {
    await fail();
    expect(failure()).not.toBe("");
    store.appendMark("theme not saved: it applies until Serat closes");
    await saved();
    expect(failure()).toBe("");
    expect(marks()).toBe("theme not saved: it applies until Serat closes");
    expect(live().text()).toBe("");
  });

  it("keeps a failure that still holds when another message takes the marks", async () => {
    await io();
    store.setMark("link: b.md");
    await flushPromises();
    expect(panel()).toContain("busy");
    expect(marks()).toBe("link: b.md");
  });

  it("leaves another message alone when a retry fails again", async () => {
    await io();
    store.setMark("link: b.md");
    await io("again");
    expect(marks()).toBe("link: b.md");
    expect(panel()).toContain("again");
  });

  it("takes it down when the buffer becomes clean without a save", async () => {
    await io("a \u00b7 b");
    await emit("dirty-changed", false);
    expect(failure()).toBe("");
    expect(live().text()).toBe("");
  });

  it("speaks a failure once, whatever each retry's error says", async () => {
    await io("first");
    expect(live().text()).toBe(SAID);
    let changes = 0;
    const observer = new MutationObserver(() => (changes += 1));
    observer.observe(live().element, { childList: true, characterData: true, subtree: true });
    await io("second");
    await io("third");
    expect(panel()).toContain("third");
    expect(changes).toBe(0);
    observer.disconnect();
  });

  it("says why in Serat's words, with the system's message in the panel alone", async () => {
    const error: IpcError = { kind: "io", path: "a.md", message: "No space left on device (os error 28)" };
    await outcome({ kind: "rejected", error });
    const plain = "not saved: the system would not write the file";
    expect(failure()).toBe(plain);
    const button = wrapper.find('[data-testid="save-failure-toggle"]');
    expect(button.attributes("title")).toBe(plain);
    expect(button.text()).not.toContain("No space");
    expect(live().text()).toBe(SAID);
    const system = () => wrapper.find('[data-testid="save-failure-system"]');
    expect(system().text()).toBe("System message: No space left on device (os error 28)");
    expect(system().find("bdi").text()).toBe("No space left on device (os error 28)");
    // Gone with the line, and not left under another failure's.
    await outcome({ kind: "rejected", error: { kind: "not_writable", path: "a.md" } });
    expect(system().exists()).toBe(false);
    await io();
    await saved();
    expect(system().exists()).toBe(false);
  });

  it("shows the system's message as text, never as markup", async () => {
    await io('<img src=x onerror="alert(1)">');
    const item = wrapper.find(".save-failure-item");
    expect(item.find("img").exists()).toBe(false);
    expect(panel()).toContain("<img src=x");
  });

  it("adds nothing spoken for a stale base", async () => {
    await outcome({ kind: "stale", error: { kind: "stale_hash", path: "a.md", current_hash: "x" } });
    expect(live().text()).toBe("");
  });

  it("puts the message back, and speaks it again, when a later save fails after one went through", async () => {
    await emit("dirty-changed", true);
    await io();
    await saved(); // newer text is still unsaved
    expect(failure()).toBe("");
    await io();
    expect(panel()).toContain("busy");
    expect(live().text()).toBe(SAID);
  });
});
