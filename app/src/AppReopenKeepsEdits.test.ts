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
let readError: unknown = null;
let diffAnswer: unknown = null;
let holdDiff = false;
let releaseDiff: () => void = () => {};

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
        if (readError) return Promise.reject(readError);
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
        // Only this test's editor is held: an unmounted one must not use the hold up.
        if (!holdSave || !String(args.base_hash).includes(`Title ${run}`)) return apply();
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
        if (diffAnswer) {
          const answer = diffAnswer;
          if (!holdDiff) return Promise.resolve(answer);
          return new Promise((resolve) => (releaseDiff = () => resolve(answer)));
        }
        return held.get(path)?.includes(args.base_hash as string) ? Promise.resolve(null) : stale();
      case "rebase_buffer": {
        const lines = now().split("\n"); // Keep mine: the whole file becomes the buffer
        const to = { line: lines.length - 1, col: lines[lines.length - 1].length };
        return Promise.resolve([{ from: { line: 0, col: 0 }, to, insert: args.buffer }]);
      }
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
const { useVaultStore } = await import("@/stores/vault");

// Its own text in every test: an editor an earlier test unmounted can still save later, and its base must
// not match this test's disk.
let ORIGINAL = "";
let run = 0;
let wrapper: VueWrapper;
let pinia: ReturnType<typeof createPinia>;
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

const emitChange = async (payload: Record<string, unknown>) => {
  handlers.get("note://external-change")?.forEach((h) => h({ payload: { vault_id: "v1", path: "a.md", ...payload } }));
  await settle();
};
/** serat-app's event for `from` becoming `to` by one line added at the end. */
const appended = (from: string, to: string, base = from) => {
  const end = { line: from.split("\n").length - 1, col: 0 };
  return {
    kind: "changed",
    base_hash: hashOf(base),
    new_hash: hashOf(to),
    edits: [{ from: end, to: end, insert: to.slice(from.length) }],
    whole: false,
  };
};
const footer = () => wrapper.find("footer").text();

const noteHit = (path: string, text: string, needle: string, ord: number): SearchHit => ({
  path,
  title: null,
  kind: "note",
  mime: null,
  sidecar_path: null,
  snippet: needle,
  location: {
    kind: "note",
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
  pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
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
  ORIGINAL = `# Title ${(run += 1)}\n\nfirst\n\nthe last paragraph\n`;
  disk.clear();
  disk.set("a.md", ORIGINAL);
  disk.set("b.md", "# B\n");
  held.clear();
  calls.length = 0;
  refused.length = 0;
  handlers.clear();
  holdSave = false;
  holdRead = false;
  readError = null;
  diffAnswer = null;
  holdDiff = false;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(async () => {
  wrapper.unmount();
  await settle(); // the editor saves on unmount: let it finish before the next test sets up its disk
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

  it("leaves focus in the tree on ArrowRight over the open note", async () => {
    await start();
    await treeClick("a.md");
    const tree = wrapper.find('[role="tree"]');
    (tree.element as HTMLElement).focus();
    const reads = of("read_file").length;
    await tree.trigger("keydown", { key: "ArrowRight" });
    await settle();
    expect(of("read_file").length).toBe(reads + 1); // it did reopen
    expect(document.activeElement).toBe(tree.element);
  });

  it("does not read a note with unsaved edits", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    const reads = of("read_file").length;
    await treeClick("a.md");
    expect(of("read_file").length).toBe(reads);
  });

  it("does not install a read that typing, saving and taking it back outlasted", async () => {
    await start();
    await treeClick("a.md");
    disk.set("a.md", "older\n"); // what the read returns
    holdRead = true;
    await treeClick("a.md");
    disk.set("a.md", ORIGINAL);
    type("x");
    await editor().triggerSave();
    editor().getView().dispatch({ changes: { from: 0, to: 1 } });
    await editor().triggerSave();
    expect(editor().getText()).toBe(ORIGINAL);
    releaseRead();
    await settle();
    expect(editor().getText()).toBe(ORIGINAL);
  });

  it("does not install a read that an external change overtook", async () => {
    await start();
    await treeClick("a.md");
    const first = `${ORIGINAL}first\n`;
    const second = `${first}second\n`;
    disk.set("a.md", first);
    holdRead = true;
    await treeClick("a.md");
    await emitChange(appended(ORIGINAL, first));
    disk.set("a.md", second);
    held.get("a.md")!.push(hashOf(first));
    await emitChange(appended(first, second));
    releaseRead();
    await settle();
    expect(editor().getText()).toBe(second);
  });

  it("keeps the undo history after a change the editor already took in", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    await editor().triggerSave();
    const saved = `typed. ${ORIGINAL}`;
    const changed = `${saved}outside\n`;
    disk.set("a.md", changed);
    held.get("a.md")!.push(hashOf(changed));
    await emitChange(appended(saved, changed));
    await treeClick("a.md");
    editor().undo();
    expect(editor().getText()).toBe(`${ORIGINAL}outside\n`);
  });

  it("loads the file when it went back to the earlier text after a change the shell could not follow", async () => {
    await start();
    await treeClick("a.md");
    const changed = `${ORIGINAL}outside\n`;
    diffAnswer = { vault_id: "v1", path: "a.md", ...appended(ORIGINAL, changed) };
    await emitChange(appended(ORIGINAL, changed, "something else")); // the editor asks for the difference
    expect(editor().getText()).toBe(changed);
    await treeClick("a.md"); // the disk says ORIGINAL again, with no event
    expect(editor().getText()).toBe(ORIGINAL);
  });

  it("leaves a later note in the editor when the read for an earlier reopen returns", async () => {
    await start();
    await treeClick("a.md");
    disk.set("a.md", "older\n");
    holdRead = true;
    await treeClick("a.md");
    await treeClick("b.md");
    releaseRead();
    await settle();
    expect(editor().getText()).toBe("# B\n");
  });

  it("leaves the viewer chosen last when a reopen was waiting for a load", async () => {
    disk.set("c.png", "");
    await start();
    await treeClick("a.md");
    type("typed. ");
    holdSave = true;
    await treeClick("b.md"); // waits for a to be saved
    await treeClick("b.md");
    await treeClick("c.png");
    releaseSave();
    await settle();
    expect(wrapper.find(".editor-column").findComponent({ name: "ViewerHost" }).exists()).toBe(true);
  });

  it.each([
    ["the tree reports it", true],
    ["only the editor hears of it", false],
  ])("lifts the deleted state of a clean note that came back with the same text, when %s", async (_name, fromTree) => {
    await start();
    await treeClick("a.md");
    const files = wrapper.findComponent(FileTree).vm;
    await emitChange({ kind: "deleted" });
    if (fromTree) {
      files.$emit("removed", "a.md");
      files.$emit("added", "a.md");
    }
    expect(wrapper.text()).toContain("deleted on disk");
    await treeClick("a.md");
    expect(wrapper.text()).not.toContain("deleted on disk");
    type("typed. ");
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("a.md")).toBe(`typed. ${ORIGINAL}`);
  });

  it.each([
    [{ kind: "not_local", path: "a.md" }, "a.md is online only now: the text shown is what was last read"],
    [{ kind: "not_utf8", path: "a.md" }, "a.md is not UTF-8 text now"],
    [{ kind: "io", message: "denied" }, "could not read a.md again"],
  ])("says why it could not read the note again, and keeps the buffer (%o)", async (error, message) => {
    await start();
    await treeClick("a.md");
    readError = error;
    await searchClick(noteHit("a.md", ORIGINAL, "the last paragraph", 2));
    expect(footer()).toContain(message);
    expect(editor().getText()).toBe(ORIGINAL);
    expect(of("read_file").filter((c) => c.args.hydrate === true)).toEqual([]);
  });

  const viewerShown = () => wrapper.findComponent({ name: "ViewerHost" }).exists();
  const backlink = async () => {
    wrapper.findComponent(BacklinksPane).vm.$emit("open", { path: "a.md", block: null });
    await settle();
  };
  const goneAndBack = async (told: boolean, text = ORIGINAL) => {
    const files = wrapper.findComponent(FileTree).vm;
    disk.delete("a.md");
    await emitChange({ kind: "deleted" });
    if (told) files.$emit("removed", "a.md");
    disk.set("a.md", text);
    if (told) files.$emit("added", "a.md");
    await settle();
  };
  const idle = async () => {
    await new Promise((resolve) => setTimeout(resolve, 1100));
    await settle();
  };

  describe("after the open note was deleted and is back (B1)", () => {
    it("saves what is typed next: clean buffer, same text, the tree silent", async () => {
      await start();
      await treeClick("a.md");
      await goneAndBack(false);
      await backlink();
      type("X ");
      await idle();
      expect(disk.get("a.md")).toBe(`X ${ORIGINAL}`);
    });

    it("saves at window close: clean buffer, same text, the tree silent", async () => {
      await start();
      await treeClick("a.md");
      await goneAndBack(false);
      await backlink();
      type("X ");
      handlers.get("app://closing")?.forEach((h) => h({ payload: { vault_id: "v1", deadline_ms: 2000 } }));
      await settle();
      expect(disk.get("a.md")).toBe(`X ${ORIGINAL}`);
    });

    it("saves what is typed next: clean buffer, other text with its event, the tree silent", async () => {
      await start();
      await treeClick("a.md");
      const other = `${ORIGINAL}new\n`;
      await goneAndBack(false, other);
      held.get("a.md")!.push(hashOf(other));
      await emitChange(appended(ORIGINAL, other));
      await backlink();
      type("X ");
      await idle();
      expect(disk.get("a.md")).toBe(`X ${other}`);
    });

    it("saves on the save command: unsaved edits, same text, the tree told", async () => {
      await start();
      await treeClick("a.md");
      type("X ");
      await goneAndBack(true);
      await backlink();
      expect(wrapper.text()).not.toContain("deleted on disk");
      expect(editor().getText()).toBe(`X ${ORIGINAL}`);
      type("Y ");
      await editor().triggerSave();
      await settle();
      expect(disk.get("a.md")).toBe(`Y X ${ORIGINAL}`);
    });

    it("says so and keeps the unsaved text when the file came back with other text", async () => {
      await start();
      await treeClick("a.md");
      type("X ");
      await goneAndBack(true, "other\n");
      held.clear();
      await backlink();
      expect(footer()).toContain("your unsaved text could not be saved over what is there now");
      expect(editor().getText()).toBe(`X ${ORIGINAL}`);
      expect(disk.get("a.md")).toBe("other\n");
    });

    it("takes that line down once a save goes through", async () => {
      await start();
      await treeClick("a.md");
      type("X ");
      await goneAndBack(true, "other\n");
      held.clear();
      await backlink();
      expect(footer()).toContain("is back, but");
      expect(wrapper.find('[data-testid="save-failure-live"]').text()).toBe("Not saved. The status bar says why.");
      emitEditor("save-outcome", { kind: "saved", written: { path: "a.md", hash: "h", mtime_ms: 0, bytes: 0 } });
      await settle();
      expect(footer()).not.toContain("is back, but");
    });

    it("does not overwrite what is typed while the second read runs", async () => {
      await start();
      await treeClick("a.md");
      type("X ");
      await goneAndBack(true);
      holdSave = true;
      await backlink(); // waits for the flush
      holdRead = true;
      releaseSave();
      await settle();
      type("Y ");
      releaseRead();
      await settle();
      expect(editor().getText()).toBe(`Y X ${ORIGINAL}`);
    });
  });

  it.each([
    ["the editor", async () => emitChange({ path: "b.md", kind: "deleted" })],
    ["the tree", async () => void wrapper.findComponent(FileTree).vm.$emit("removed", "b.md")],
  ])("records a removal reported by %s while the note is first loading (N3)", async (_name, report) => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    holdSave = true;
    await treeClick("b.md");
    await report();
    releaseSave();
    await settle();
    const loads = of("note_opened").length;
    await treeClick("b.md"); // same text: read and installed again only because of the removal
    expect(of("note_opened").length).toBe(loads + 1);
  });

  it("does not install a note whose read returns after another pane was chosen", async () => {
    disk.set("c.png", "");
    await start();
    await treeClick("a.md");
    holdRead = true;
    await treeClick("b.md");
    await treeClick("c.png");
    releaseRead();
    await settle();
    expect(editor().getText()).toBe(ORIGINAL);
    expect(viewerShown()).toBe(true);
  });

  // #441: a note chosen earlier is never installed, and a file for the viewer ends the wait for it.
  it("installs no note that the viewer was chosen over, and keeps the pane", async () => {
    disk.set("c.png", "");
    await start();
    await treeClick("a.md");
    type("typed. ");
    holdSave = true;
    await treeClick("b.md");
    await treeClick("c.png");
    releaseSave();
    await settle();
    expect(useVaultStore(pinia).openNote).toBe("a.md");
    expect(viewerShown()).toBe(true);
  });

  it("takes \"not opened\" down once the text is safe", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    disk.set("a.md", "other\n"); // the flush is refused
    await treeClick("b.md");
    expect(footer()).toContain("not opened");
    expect(wrapper.find('[data-testid="save-failure-live"]').text()).toBe("Not saved. The status bar says why.");
    emitEditor("dirty-changed", false);
    await settle();
    expect(footer()).not.toContain("not opened");
  });

  it("does not say a superseded load was not opened", async () => {
    disk.set("c.png", "");
    await start();
    await treeClick("a.md");
    type("typed. ");
    disk.set("a.md", "other\n"); // the flush is refused
    holdSave = true;
    await treeClick("b.md");
    await treeClick("c.png");
    releaseSave();
    await settle();
    expect(footer()).not.toContain("not opened");
  });

  it("no longer calls the note missing once a note of that name is created", async () => {
    await start();
    await treeClick("a.md");
    type("typed. ");
    disk.delete("a.md");
    wrapper.findComponent(FileTree).vm.$emit("removed", "a.md");
    await settle();
    const missing = () => wrapper.findComponent(BacklinksPane).props("missing");
    expect(missing()).toBe(true);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "o", code: "KeyO", ctrlKey: true }));
    await settle();
    await (wrapper.findComponent(QuickSwitcher).props("createNote") as (name: string) => Promise<unknown>)("a");
    await settle();
    expect(missing()).toBe(false);
  });

  it("opens the next note after a load that threw", async () => {
    await start();
    await treeClick("a.md");
    const view = editor().getView() as unknown as { setState: (s: unknown) => void };
    const original = view.setState.bind(view);
    view.setState = () => {
      throw new Error("boom");
    };
    await treeClick("b.md");
    view.setState = original;
    await treeClick("b.md");
    expect(editor().getText()).toBe("# B\n");
  });

  it("lets a later open go on after a load that threw", async () => {
    disk.set("c.md", "# C\n");
    await start();
    await treeClick("a.md");
    type("typed. ");
    const view = editor().getView() as unknown as { setState: (s: unknown) => void };
    const original = view.setState.bind(view);
    view.setState = () => {
      view.setState = original;
      throw new Error("boom");
    };
    holdSave = true;
    await treeClick("b.md");
    releaseSave();
    await settle();
    await treeClick("c.md");
    expect(editor().getText()).toBe("# C\n");
  });

  it("still installs what is on disk when an outside change is reported while the edits are flushed", async () => {
    await start();
    await treeClick("a.md");
    type("X ");
    await goneAndBackHere();
    holdSave = true;
    await backlinkHere();
    await emitChange(appended(ORIGINAL, `${ORIGINAL}late\n`, "something else"));
    releaseSave();
    await settle();
    type("Y ");
    expect((await editor().triggerSave())?.kind).toBe("saved");
    expect(disk.get("a.md")).toBe(`Y X ${ORIGINAL}`);
  });

  it("lifts a deleted state the editor learned by asking, once the tree says the note is back", async () => {
    await start();
    await treeClick("a.md");
    diffAnswer = { kind: "deleted", vault_id: "v1", path: "a.md" };
    await emitChange(appended(ORIGINAL, `${ORIGINAL}x\n`, "something else")); // the editor asks
    expect(wrapper.text()).toContain("deleted on disk");
    const files = wrapper.findComponent(FileTree).vm;
    files.$emit("removed", "a.md");
    files.$emit("added", "a.md");
    await backlinkHere();
    expect(wrapper.text()).not.toContain("deleted on disk");
  });

  async function backlinkHere(): Promise<void> {
    wrapper.findComponent(BacklinksPane).vm.$emit("open", { path: "a.md", block: null });
    await settle();
  }
  async function goneAndBackHere(): Promise<void> {
    await emitChange({ kind: "deleted" });
    await settle();
  }

  /** A change against a base the editor does not hold: it asks, and learns the note is gone. No event
   * says so, and the tree says nothing. */
  const learnsByAsking = async () => {
    diffAnswer = { kind: "deleted", vault_id: "v1", path: "a.md" };
    await emitChange(appended(ORIGINAL, `${ORIGINAL}x\n`, "something else"));
    expect(wrapper.text()).toContain("deleted on disk");
  };

  it.each([
    ["clean", ""],
    ["with unsaved edits", "U "],
  ])("saves again after a removal the editor learned only by asking, %s", async (_name, before) => {
    await start();
    await treeClick("a.md");
    if (before) type(before);
    await learnsByAsking();
    await backlink();
    expect(wrapper.text()).not.toContain("deleted on disk");
    type("X ");
    await idle();
    expect(disk.get("a.md")).toBe(`X ${before}${ORIGINAL}`);
  });

  it("does not install a read older than a difference the editor applied while it ran", async () => {
    await start();
    await treeClick("a.md");
    const changed = `${ORIGINAL}outside\n`;
    diffAnswer = { vault_id: "v1", path: "a.md", ...appended(ORIGINAL, changed) };
    holdDiff = true;
    await emitChange(appended(ORIGINAL, changed, "something else"));
    holdRead = true;
    await backlink(); // reads the old text
    releaseDiff();
    await settle();
    releaseRead();
    await settle();
    expect(editor().getText()).toBe(changed);
  });

  it("takes the not-saved line down once Keep mine and a switch have saved the text", async () => {
    await start();
    await treeClick("a.md");
    type("X ");
    await goneAndBack(true, "other\n");
    held.clear();
    await backlink();
    expect(footer()).toContain("could not be saved over what is there now");
    diffAnswer = {
      kind: "changed",
      vault_id: "v1",
      path: "a.md",
      base_hash: hashOf(ORIGINAL),
      new_hash: hashOf("other\n"),
      edits: [{ from: { line: 0, col: 0 }, to: { line: 4, col: 0 }, insert: "other\n" }],
      whole: true,
    };
    await emitChange(appended(ORIGINAL, "other\n", "something else"));
    await wrapper.find('[data-testid="keep-mine"]').trigger("click");
    await settle();
    await treeClick("b.md");
    expect(disk.get("a.md")).toBe(`X ${ORIGINAL}`);
    expect(editor().getText()).toBe("# B\n");
    expect(footer()).not.toContain("could not be saved");
  });
});
