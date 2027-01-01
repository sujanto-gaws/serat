// #398 joined to the links (#439, #440) and to the fixes of #370, #390 and #454: what works while a note is shown
// as plain text (NFR-REL-01, FR-EDT-02, FR-EDT-03). The full layout fails here on a marker word.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Patch } from "@/ipc/generated/Patch";

const disk = new Map<string, string>();
const calls: string[] = [];
let diff: unknown = null;
const hashOf = (text: string) => `h:${text}`;
const offsetOf = (text: string, at: { line: number; col: number }) =>
  text.split("\n").slice(0, at.line).reduce((n, line) => n + line.length + 1, 0) + at.col;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    const path = args.path as string;
    calls.push(cmd);
    switch (cmd) {
      case "read_file":
        return Promise.resolve({ path, text: disk.get(path)!, hash: hashOf(disk.get(path)!) });
      case "save_patch": {
        const before = disk.get(path)!;
        if (args.base_hash !== hashOf(before)) return Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(before) });
        let text = before;
        for (const p of [...(args.patches as Patch[])].reverse()) {
          text = text.slice(0, offsetOf(before, p.from)) + p.insert + text.slice(offsetOf(before, p.to));
        }
        disk.set(path, text);
        return Promise.resolve({ path, hash: hashOf(text), mtime_ms: 1, bytes: text.length });
      }
      case "request_external_diff":
        return Promise.resolve(diff);
      case "rebase_buffer": {
        const lines = disk.get(path)!.split("\n");
        const to = { line: lines.length - 1, col: lines.at(-1)!.length };
        return Promise.resolve([{ from: { line: 0, col: 0 }, to, insert: args.buffer }]);
      }
      case "resolve_links":
        return Promise.resolve(
          (args.targets as string[]).map((target) => ({ target, path: `${target.split("#")[0]}.md`, subpath_found: true, via: "index" })),
        );
      case "note_warnings":
        return Promise.resolve({
          kind: "ready",
          value: {
            indexed_hash: hashOf(disk.get(path)!),
            type_name: "project",
            check: { kind: "checked" },
            warnings: [{ kind: "missing", field: "owner" }],
            total: 1,
          },
        });
      case "note_opened":
      case "note_closed":
      case "plugin:opener|open_url":
        return Promise.resolve();
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => Promise.resolve(1)),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

vi.mock("@/editor/links", async (original) => {
  const real = await original<typeof import("@/editor/links")>();
  const { StateField } = await import("@codemirror/state");
  const failing = StateField.define({
    create(state) {
      if (state.doc.toString().includes("BOOM398")) throw new Error("stub, #398");
      return 0;
    },
    update: (value) => value,
  });
  return { ...real, linkExtensions: (deps: Parameters<typeof real.linkExtensions>[0]) => [...real.linkExtensions(deps), failing] };
});

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useVaultStore } = await import("@/stores/vault");

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

const PLAIN = "BOOM398\n\n## Risks\n\nto [[Other]] and https://web.example/ and [x](https://y.example/)\n";

let wrapper: VueWrapper;
let pinia: ReturnType<typeof createPinia>;
const settle = async () => {
  for (let i = 0; i < 8; i += 1) await flushPromises();
};
const editor = () =>
  wrapper.getComponent(CodeMirrorEditor).vm as unknown as { getText(): string; getView(): any; triggerSave(): Promise<{ kind: string } | null> };
const view = () => editor().getView();
const openNote = () => useVaultStore(pinia).openNote;
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const type = (from: number, insert: string) =>
  view().dispatch({ changes: { from, insert }, selection: { anchor: from + insert.length }, userEvent: "input.type" });

async function open(path: string) {
  wrapper.getComponent(FileTree).vm.$emit("open", { path, newTab: false, keepFocus: false });
  await settle();
  expect(openNote()).toBe(path);
}

beforeEach(async () => {
  disk.clear();
  disk.set("Plain.md", PLAIN);
  disk.set("Home.md", "to [[Plain#Risks]]\n");
  disk.set("Other.md", "other\n");
  diff = null;
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  await settle();
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a note shown as plain text", () => {
  it("a click or Mod-Enter on a link follows nothing and opens nothing", async () => {
    await open("Plain.md");
    expect(find("plain-text-note").exists()).toBe(true);
    for (const raw of ["[[Other]]", "https://web.example/", "[x](https://y.example/)"]) {
      for (const line of view().contentDOM.querySelectorAll(".cm-line")) {
        for (const init of [{}, { ctrlKey: true }]) {
          for (const kind of ["mousedown", "mouseup", "click"]) {
            line.dispatchEvent(new MouseEvent(kind, { bubbles: true, cancelable: true, button: 0, detail: 1, ...init }));
          }
        }
      }
      view().dispatch({ selection: { anchor: view().state.doc.toString().indexOf(raw) + 2 } });
      view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
      await settle();
      // With no link to follow the key is CodeMirror's own, as on any other text: a blank line, undone at once.
      view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "z", ctrlKey: true, bubbles: true, cancelable: true }));
      expect(editor().getText(), raw).toBe(PLAIN);
    }
    expect(openNote()).toBe("Plain.md");
    expect(calls).not.toContain("plugin:opener|open_url");
    expect(calls).not.toContain("resolve_links");
  });

  it("a followed link lands on its heading and marks it", async () => {
    await open("Home.md");
    view().dispatch({ selection: { anchor: 6 } });
    view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
    await settle();
    expect(openNote()).toBe("Plain.md");
    expect(find("plain-text-note").exists()).toBe(true);
    expect(view().state.doc.lineAt(view().state.selection.main.head).text).toBe("## Risks");
    expect(view().contentDOM.querySelector(".serat-arrival")?.textContent).toBe("## Risks");
  });

  it("has the bar for its property warnings", async () => {
    await open("Plain.md");
    expect(find("type-warnings").exists()).toBe(true);
  });

  it("can compare with the file on disk, and Keep mine writes the typed text", async () => {
    await open("Plain.md");
    type(0, "mine ");
    disk.set("Plain.md", `${PLAIN}theirs\n`);
    diff = {
      kind: "changed",
      vault_id: "A",
      path: "Plain.md",
      base_hash: hashOf(PLAIN),
      new_hash: hashOf(`${PLAIN}theirs\n`),
      edits: [{ from: { line: 0, col: 0 }, to: { line: PLAIN.split("\n").length - 1, col: 0 }, insert: `${PLAIN}theirs\n` }],
      whole: true,
    };
    expect((await editor().triggerSave())?.kind).toBe("stale");
    await settle();
    await find("compare").trigger("click");
    await settle();
    expect(find("external-compare").exists()).toBe(true);
    expect(find("external-compare").text()).toContain("theirs");
    await find("compare-keep-mine").trigger("click");
    await settle();
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("Plain.md")).toBe(`mine ${PLAIN}`);
    expect(find("plain-text-note").exists()).toBe(true);
  });
});
