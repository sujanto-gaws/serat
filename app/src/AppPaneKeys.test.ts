// Cmd/Ctrl+B and Cmd/Ctrl+. (#418; FR-NAV-01, FR-EDT-01, NFR-USE-01; components.md, "Three-pane layout"): what
// they leave alone. Layout and the small window are strip-layout.spec.ts's.

import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from "@vue/test-utils";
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
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");

enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());

interface Editor {
  loadNote: (text: string, path: string, hash: string) => Promise<boolean>;
  getView: () => import("@codemirror/view").EditorView;
  getText: () => string;
  focus: () => void;
  isDirty: boolean;
}

let wrapper: VueWrapper;

/** The app with a note that holds unsaved text (the write never answers) and the caret in it. */
async function open(platform: string) {
  vi.stubGlobal("navigator", { platform, userAgent: platform, language: "en" });
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
  const editor = wrapper.getComponent(CodeMirrorEditor).vm as unknown as Editor;
  await editor.loadNote("one\ntwo\n", "a.md", "h0");
  const view = editor.getView();
  view.dispatch({ changes: { from: 0, insert: "typed " }, selection: { anchor: 3 }, userEvent: "input.type" });
  editor.focus();
  await flushPromises();
  return { editor, view };
}

const press = async (target: EventTarget, key: string, mods: KeyboardEventInit = { ctrlKey: true }) => {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, ...mods, bubbles: true, cancelable: true, composed: true }));
  await flushPromises();
};
const shut = () => wrapper.get("main.workspace").classes().filter((c) => c.endsWith("-shut"));

describe("the pane keys", () => {
  it("leave the caret and unsaved text as they were, and never drop focus on <body>", async () => {
    const { editor, view } = await open("Linux x86_64");
    const host = document.activeElement!;
    for (const key of ["b", ".", "b", "."]) {
      await press(view.contentDOM, key);
      expect(document.activeElement).toBe(host);
    }
    expect([editor.getText(), view.state.selection.main.head, editor.isDirty]).toEqual(["typed one\ntwo\n", 3, true]);

    for (const [id, key] of [["pane-tree", "b"], ["pane-context", "."]]) {
      const inside = document.createElement("button");
      document.getElementById(id)!.append(inside);
      inside.focus();
      await press(inside, key);
      expect(document.activeElement, id).toBe(host);
      inside.remove();
    }
    expect(shut()).toEqual(["tree-shut", "context-shut"]);
    expect([editor.getText(), view.state.selection.main.head]).toEqual(["typed one\ntwo\n", 3]);
  });

  it("do nothing while the switcher or the palette is open", async () => {
    await open("Linux x86_64");
    for (const key of ["o", "k"]) {
      await press(window, key);
      expect(wrapper.find('[aria-controls="cp-list"], [aria-controls="qs-list"]').exists(), `Ctrl+${key} opened`).toBe(true);
      await press(window, "b");
      await press(window, ".");
      expect(shut()).toEqual([]);
      await press(document.activeElement!, "Escape", {});
    }
    await press(window, "b"); // shut again, the keys work
    expect(shut()).toEqual(["tree-shut"]);
  });

  it("do nothing while the tree's menu has focus", async () => {
    await open("Linux x86_64");
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    menu.tabIndex = -1;
    document.getElementById("pane-tree")!.append(menu);
    menu.focus();
    await press(menu, "b");
    expect(shut()).toEqual([]);
    expect(document.activeElement).toBe(menu);
    menu.remove();
  });

  it("on macOS are Cmd, and Ctrl+B stays cursor-left in the editor", async () => {
    const { view } = await open("MacIntel");
    await press(view.contentDOM, "b", { ctrlKey: true, keyCode: 66 });
    expect(view.state.selection.main.head).toBe(2);
    expect(shut()).toEqual([]);
    await press(view.contentDOM, "b", { metaKey: true, keyCode: 66 });
    expect(shut()).toEqual(["tree-shut"]);
    expect(view.state.selection.main.head).toBe(2);
  });
});
