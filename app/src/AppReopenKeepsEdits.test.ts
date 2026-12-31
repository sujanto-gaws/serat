// NFR-REL-01: opening the note that is already open must not put older text in the editor. The mock serves
// what was actually saved, checks a save's base hash and keeps the bases a pane registered, as serat-app does.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Patch } from "@/ipc/generated/Patch";
import type { SearchHit } from "@/ipc/generated/SearchHit";

const disk = new Map<string, string>();
const held = new Map<string, string[]>();
const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
const refused: string[] = [];
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();
let tree: ((m: unknown) => void) | null = null;
let results: SearchHit[] = [];
let holdRead = false;
let releaseRead: () => void = () => {};
let holdSave = false;
let releaseSave: () => void = () => {};

const hashOf = (text: string) => `h:${text}`;
const offsetOf = (text: string, at: { line: number; col: number }) =>
  text.split("\n").slice(0, at.line).reduce((n, line) => n + line.length + 1, 0) + at.col;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    const now = () => disk.get(path)!;
    const stale = () => Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(now()) });
    switch (cmd) {
      case "read_file": {
        if (!disk.has(path)) return Promise.reject({ kind: "not_found", path });
        const file = { path, text: now(), hash: hashOf(now()) }; // the disk as it was when asked
        if (!holdRead) return Promise.resolve(file);
        holdRead = false;
        return new Promise((resolve) => (releaseRead = () => resolve(file)));
      }
      case "save_patch": {
        const apply = () => {
          if (args.base_hash !== hashOf(now())) {
            refused.push(path);
            return stale();
          }
          let text = now();
          for (const p of [...(args.patches as Patch[])].reverse()) {
            text = text.slice(0, offsetOf(now(), p.from)) + p.insert + text.slice(offsetOf(now(), p.to));
          }
          disk.set(path, text);
          held.get(path)?.push(hashOf(text));
          return Promise.resolve({ path, hash: hashOf(text), mtime_ms: 1, bytes: text.length });
        };
        if (!holdSave) return apply();
        holdSave = false;
        return new Promise((resolve, reject) => (releaseSave = () => void apply().then(resolve, reject)));
      }
      case "note_opened":
        if (args.base_hash !== hashOf(now())) return stale();
        held.set(path, [args.base_hash as string]);
        return Promise.resolve();
      case "note_closed":
        held.delete(path);
        return Promise.resolve();
      case "request_external_diff":
        return held.get(path)?.includes(args.base_hash as string) ? Promise.resolve(null) : stale();
      case "write_file":
        disk.set(path, args.text as string);
        return Promise.resolve({ path, hash: hashOf(args.text as string), mtime_ms: 1, bytes: 0 });
      case "search":
        return Promise.resolve({ kind: "ready", value: { kind: "hits", items: results } });
      case "asset_info":
        return Promise.resolve({ path, mime: "image/png", bytes: 1, viewable: false, sidecar_path: null });
      case "open_tree": {
        const channel = raw.onMessage as { onmessage: (m: unknown) => void };
        tree = (m) => channel.onmessage(m);
        return Promise.resolve();
      }
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return Promise.resolve(() => undefined);
  }),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: BacklinksPane } = await import("@/panes/BacklinksPane.vue");
const { default: QuickSwitcher } = await import("@/overlays/QuickSwitcher.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");

const ORIGINAL = "# Title\n\nfirst\n\nthe last paragraph\n";
let wrapper: VueWrapper;
const settle = async () => {
  for (let i = 0; i < 6; i += 1) await flushPromises();
};
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
type Editor = {
  getText(): string;
  getView(): { dispatch(s: object): void; state: { selection: { main: { head: number } } } };
  undo(): void;
  triggerSave(): Promise<{ kind: string } | null>;
};
const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const emitEditor = (name: string, ...args: unknown[]) => wrapper.findComponent(CodeMirrorEditor).vm.$emit(name as never, ...(args as never[]));
const type = (text: string) => editor().getView().dispatch({ changes: { from: 0, insert: text } });

const noteHit = (path: string, text: string, needle: string, ord: number): SearchHit => ({
  path,
  title: null,
  kind: "note",
  mime: null,
  sidecar_path: null,
  snippet: needle,
  block: {
    block_id: 1,
    ord,
    heading_path: null,
    byte_start: text.indexOf(needle),
    byte_end: text.indexOf(needle) + needle.length,
    note_hash: hashOf(text),
  },
});

async function start(): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await settle();
}
async function treeClick(path: string): Promise<void> {
  tree?.({ kind: "listing", dir: "", entries: [...disk.keys()].map((name) => ({ name, kind: "note", sidecar: false })) });
  await settle();
  await wrapper.find(`[data-path="${path}"]`).trigger("click");
  await settle();
}
async function searchClick(hit: SearchHit): Promise<void> {
  if (!wrapper.find('[data-testid="search-input"]').exists()) {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "F", code: "KeyF", ctrlKey: true, shiftKey: true }));
    await settle();
  }
  results = [hit];
  const input = wrapper.find('[data-testid="search-input"]');
  await input.setValue(`q ${of("search").length}`);
  await input.trigger("keydown", { key: "Enter" });
  await settle();
  await wrapper.find(".serat-hit").trigger("click");
  await settle();
}

const routes: Array<[string, () => Promise<void>]> = [
  ["tree row", () => treeClick("a.md")],
  ["search hit", () => searchClick(noteHit("a.md", ORIGINAL, "the last paragraph", 2))],
  ["link", async () => void (emitEditor("open-note", "a.md", null), await settle())],
  ["backlink", async () => void (wrapper.findComponent(BacklinksPane).vm.$emit("open", { path: "a.md", block: null }), await settle())],
  [
    "quick switcher",
    async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "o", code: "KeyO", ctrlKey: true }));
      await settle();
      wrapper.findComponent(QuickSwitcher).vm.$emit("open", { path: "a.md", newTab: false, heading: null });
      await settle();
    },
  ],
];

beforeEach(() => {
  disk.clear();
  disk.set("a.md", ORIGINAL);
  disk.set("b.md", "# B\n");
  held.clear();
  calls.length = 0;
  refused.length = 0;
  handlers.clear();
  holdSave = false;
  holdRead = false;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe.each(routes)("reopening the open note from a %s", (_name, reopen) => {
  it("keeps the unsaved text, its undo history and a base the next save is accepted on", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    await reopen();
    expect(editor().getText()).toBe(`typed. ${ORIGINAL}`);
    type("more. ");
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("a.md")).toBe(`more. typed. ${ORIGINAL}`);
    expect(refused).toEqual([]);
    editor().undo();
    expect(editor().getText()).not.toContain("more. ");
  });
});

describe("reopening the open note", () => {
  it("reveals the block on the open buffer", async () => {
    await start();
    await treeClick("a.md");
    await searchClick(noteHit("a.md", ORIGINAL, "the last paragraph", 2));
    expect(editor().getView().state.selection.main.head).toBe(ORIGINAL.indexOf("the last"));
  });

  it("reveals the exact block in a CRLF note", async () => {
    const crlf = ORIGINAL.replace(/\n/g, "\r\n");
    disk.set("a.md", crlf);
    await start();
    await treeClick("a.md");
    await searchClick(noteHit("a.md", crlf, "the last paragraph", 2));
    expect(editor().getView().state.selection.main.head).toBe(ORIGINAL.indexOf("the last"));
    expect(wrapper.find("footer").text()).not.toContain("approximate");
  });

  it("reveals by position, and says so, when the buffer has moved on from the indexed text", async () => {
    await start();
    await treeClick("a.md");
    type("new paragraph\n\n");
    await searchClick(noteHit("a.md", ORIGINAL, "the last paragraph", 2));
    expect(wrapper.find("footer").text()).toContain("approximate location");
    expect(editor().getText()).toContain("new paragraph");
  });

  it("an external change arriving at the same moment is still merged, and the save is accepted", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    const changed = `${ORIGINAL}from outside\n`;
    disk.set("a.md", changed);
    held.get("a.md")!.push(hashOf(changed));
    const clicked = treeClick("a.md");
    const end = { line: 5, col: 0 };
    handlers.get("note://external-change")?.forEach((h) =>
      h({
        payload: {
          kind: "changed",
          vault_id: "v1",
          path: "a.md",
          base_hash: hashOf(ORIGINAL),
          new_hash: hashOf(changed),
          edits: [{ from: end, to: end, insert: "from outside\n" }],
          whole: false,
        },
      }),
    );
    await clicked;
    expect(editor().getText()).toBe(`typed. ${changed}`);
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("a.md")).toBe(`typed. ${changed}`);
  });

  it("while another note is still loading, ends on the note chosen last, with its saved text", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    holdSave = true;
    await treeClick("b.md"); // b's load waits for a to be saved
    await treeClick("a.md");
    releaseSave();
    await settle();
    expect(editor().getText()).toBe(`typed. ${ORIGINAL}`);
    expect(disk.get("a.md")).toBe(`typed. ${ORIGINAL}`);
  });

  it.each(routes)("brings in an external change the clean buffer missed, from a %s", async (_name, reopen) => {
    await start();
    await treeClick("a.md");
    const changed = `${ORIGINAL}from outside\n`;
    disk.set("a.md", changed); // no event
    await reopen();
    expect(editor().getText()).toBe(changed);
    type("typed. ");
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("a.md")).toBe(`typed. ${changed}`);
  });

  it("keeps the clean buffer and its undo history when the file says the same", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    await editor().triggerSave();
    await treeClick("a.md");
    editor().undo();
    expect(editor().getText()).toBe(ORIGINAL);
  });

  it.each([
    ["still unsaved", false],
    ["already saved", true],
  ])("keeps what is typed while the read runs, %s", async (_name, save) => {
    await start();
    await treeClick("a.md");
    disk.set("a.md", `${ORIGINAL}from outside\n`); // so the read differs from the buffer
    holdRead = true;
    await treeClick("a.md");
    disk.set("a.md", ORIGINAL); // as the typed text is saved over what the editor knows
    type("typed. ");
    if (save) expect((await editor().triggerSave())?.kind).toBe("saved");
    releaseRead();
    await settle();
    expect(editor().getText()).toBe(`typed. ${ORIGINAL}`);
    editor().undo();
    expect(editor().getText()).toBe(ORIGINAL);
  });

  it("says what works when a save is refused: the text is kept and the choice is on the note", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    disk.set("a.md", "other\n");
    held.clear();
    expect((await editor().triggerSave())?.kind).toBe("stale");
    await settle();
    expect(wrapper.find("footer").text()).toContain("your text is kept; see the notice on the note");
    expect(wrapper.findComponent(CodeMirrorEditor).find('[data-testid="keep-mine"]').exists()).toBe(true);
    await treeClick("a.md");
    expect(editor().getText()).toBe(`typed. ${ORIGINAL}`);
  });

  it("reads again a clean note that was removed and came back", async () => {
    await start();
    await treeClick("a.md");
    const files = wrapper.findComponent(FileTree).vm;
    files.$emit("removed", "a.md");
    disk.set("a.md", "replaced\n");
    files.$emit("added", "a.md");
    await treeClick("a.md");
    expect(editor().getText()).toBe("replaced\n");
  });

  it("keeps a clean buffer while the note is gone", async () => {
    await start();
    await treeClick("a.md");
    wrapper.findComponent(FileTree).vm.$emit("removed", "a.md");
    wrapper.findComponent(BacklinksPane).vm.$emit("open", { path: "a.md", block: null });
    await settle();
    expect(editor().getText()).toBe(ORIGINAL);
  });
});
