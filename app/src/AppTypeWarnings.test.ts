// The type warning bar in the app (type-warnings.md; #370; FR-STR-01, NFR-USE-03): where it stands, what covers
// it, and the command. The bar itself is warnings/TypeWarningBar.test.ts's.
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

const calls: string[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((command: string) => {
    calls.push(command);
    if (command !== "note_warnings") return new Promise(() => {});
    return Promise.resolve({
      kind: "ready",
      value: {
        indexed_hash: "h0",
        type_name: "project",
        check: { kind: "checked" },
        warnings: [{ kind: "missing", field: "owner" }, { kind: "missing", field: "due" }],
        total: 2,
      },
    });
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
/** Answers the paint mark; the bar asks nothing before it. */
let painted: (ms: number | null) => void;
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>((done) => (painted = done))),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");
const { useVaultStore } = await import("@/stores/vault");
const { useHydrationStore } = await import("@/stores/hydration");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");

enableAutoUnmount(afterEach);

const chord = (key: string) => window.dispatchEvent(new KeyboardEvent("keydown", { key, ctrlKey: true, bubbles: true, cancelable: true }));

async function app({ paint = true } = {}) {
  calls.length = 0;
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  const wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  if (paint) painted(1);
  await flushPromises();
  const editor = wrapper.getComponent(CodeMirrorEditor).vm as unknown as { loadNote: (t: string, p: string, h: string) => Promise<boolean> };
  return { wrapper, editor, store: useVaultStore(pinia), hydration: useHydrationStore(pinia) };
}
const command = async (wrapper: Awaited<ReturnType<typeof app>>["wrapper"]) => {
  chord("k");
  await flushPromises();
  return wrapper.findAll('[role="option"]').find((o) => o.text().includes("Show type warnings"))!;
};

describe("the type warning bar in the app", () => {
  it("asks for the open note and stands under the editor, in its pane", async () => {
    const { wrapper, editor, store } = await app();
    expect(calls).not.toContain("note_warnings");
    await editor.loadNote("a\n", "Alpha.md", "h0");
    store.setOpenBuffer("Alpha.md", "h0");
    await flushPromises();
    const bar = wrapper.get('[data-testid="type-warnings"]').element;
    const surface = wrapper.get('[data-testid="serat-editor"]').element;
    expect(bar.closest(".note-pane")).toBe(surface.parentElement);
    expect(surface.compareDocumentPosition(bar) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(wrapper.find(".statusbar").element.contains(bar)).toBe(false);
  });

  it("asks nothing before the first paint is marked", async () => {
    const { wrapper, store } = await app({ paint: false });
    store.setOpenBuffer("Alpha.md", "h0");
    await flushPromises();
    expect(calls).not.toContain("note_warnings");
    painted(1);
    await flushPromises();
    expect(calls.filter((c) => c === "note_warnings")).toHaveLength(1);
    expect(wrapper.find('[data-testid="type-warnings"]').exists()).toBe(true);
  });

  it("asks after ten seconds where the paint mark never settles", async () => {
    vi.useFakeTimers();
    try {
      const { store } = await app({ paint: false });
      store.setOpenBuffer("Alpha.md", "h0");
      await vi.advanceTimersByTimeAsync(9_000);
      expect(calls).not.toContain("note_warnings");
      await vi.advanceTimersByTimeAsync(1_000);
      expect(calls).toContain("note_warnings");
    } finally {
      vi.useRealTimers();
    }
  });

  it("announces nothing by itself under the compare view", async () => {
    const { wrapper, store } = await app();
    const compare = document.createElement("div");
    compare.dataset.testid = "external-compare";
    wrapper.get(".editor-column").element.append(compare);
    store.setOpenBuffer("Alpha.md", "h0");
    await flushPromises();
    expect(wrapper.find('[data-testid="type-warnings"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="type-warnings-live"]').text()).toBe("");
    compare.remove();
  });

  it("goes under the online-only pane, and the command is then greyed with why", async () => {
    const { wrapper, store, hydration } = await app();
    store.setOpenBuffer("Alpha.md", "h0");
    await flushPromises();
    hydration.offer("far.md");
    await flushPromises();
    expect(wrapper.find('[data-testid="type-warnings"]').exists()).toBe(false);
    const row = await command(wrapper);
    expect(row.classes()).toContain("unavailable");
    expect(row.attributes("aria-label")).toContain("unavailable: Open a note first");
  });

  it("is greyed with no note open", async () => {
    const { wrapper } = await app();
    expect((await command(wrapper)).classes()).toContain("unavailable");
  });

  it("opens and takes focus from the palette", async () => {
    const { wrapper, store } = await app();
    store.setOpenBuffer("Alpha.md", "h0");
    await flushPromises();
    await (await command(wrapper)).trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get(".type-warnings-list li").element);
  });
});
