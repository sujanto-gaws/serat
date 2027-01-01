// Task #441 (FR-VLT-01, FR-EDT-01, NFR-REL-01, NFR-USE-01, US-06): what shows while a save that does not return is
// waited for (screens/editor.md, "A switch that waits for a save" and "Another note that waits for a save").
// The disk is kept here and patched only when a save is answered, so that "nothing typed is lost" is read off it.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { offsetAt, textFromString } from "@/editor/patches";
import type { Patch } from "@/ipc/generated/Patch";

type Reply = (args: never) => unknown;
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();
let replies: Record<string, Reply> = {};
const calls: Array<{ cmd: string; args: unknown }> = [];

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, wrapped?: { args?: unknown }) => {
    const args = wrapped?.args ?? wrapped;
    calls.push({ cmd, args });
    return replies[cmd] ? replies[cmd]!(args as never) : new Promise(() => {});
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (e: { payload: unknown }) => void) => {
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return () => undefined;
  }),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { default: NotLocalFiles } = await import("@/hydrate/NotLocalFiles.vue");
const { default: ViewerHost } = await import("@/viewers/ViewerHost.vue");
const { default: QuickSwitcher } = await import("@/overlays/QuickSwitcher.vue");
const { useVaultStore } = await import("@/stores/vault");

type Editor = {
  getText(): string;
  getView(): { state: { doc: { length: number }; readOnly: boolean }; dispatch(spec: unknown): void; hasFocus: boolean };
  triggerSave(): Promise<unknown>;
};

/** A save that waits for its answer: `land` writes the disk, `fail` leaves it. */
interface Held {
  path: string;
  land(): void;
  fail(): void;
}

let disk: Map<string, string>;
let held: Held[];
/** Saves are held back until a test answers them. */
let holding: boolean;
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;

const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const at = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args as Record<string, unknown>);
const said = () => at("switch-status").text();
const spoken = () => at("wait-said").text();
const lines = () => (at("save-failure-lines").exists() ? at("save-failure-lines").element.textContent! : "");
const panel = () => at("save-failure-panel");
const panelOpen = () => panel().exists() && panel().isVisible();
const panelHasFocus = () => panel().exists() && document.activeElement === panel().element;
const idle = async (ms = 0) => {
  await vi.advanceTimersByTimeAsync(ms);
  await flushPromises();
};

function apply(path: string, patches: Patch[]): void {
  const text = disk.get(path)!;
  const base = textFromString(text);
  let out = "";
  let from = 0;
  for (const p of patches) {
    out += text.slice(from, offsetAt(base, p.from)) + p.insert;
    from = offsetAt(base, p.to);
  }
  disk.set(path, out + text.slice(from));
}

let hashes = 0;
const answered = (path: string) => ({ path, hash: `h${(hashes += 1)}`, mtime_ms: 0, bytes: 0 });

function save(path: string, write: () => void, recreates = false): Promise<unknown> {
  /** As the backend answers a patch for a file that is not there. */
  const gone = () => !disk.has(path) && !recreates;
  const missing = { kind: "not_found", path };
  if (!holding) {
    if (gone()) return Promise.reject(missing);
    write();
    return Promise.resolve(answered(path));
  }
  return new Promise((resolve, reject) => {
    held.push({
      path,
      land: () => {
        if (gone()) return reject(missing);
        write();
        resolve(answered(path));
      },
      fail: () => reject({ kind: "io", path, message: "disk full" }),
    });
  });
}

async function start(open = "a.md"): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/a", vault_id: "A", open, exit_after_ready: false } as never;
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  await idle();
}
async function type(insert: string): Promise<void> {
  const view = editor().getView();
  view.dispatch({ changes: { from: view.state.doc.length, insert }, userEvent: "input.type" });
  await idle();
}
async function openVault(): Promise<void> {
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
  await idle();
  await wrapper.get('[data-testid="command-palette"] input').setValue("Open vault");
  await wrapper.get('[data-testid="command-palette"] input').trigger("keydown", { key: "Enter" });
  await idle();
}
async function choose(path: string, keepFocus = false): Promise<void> {
  wrapper.findComponent(FileTree).vm.$emit("open", { path, newTab: false, keepFocus });
  await idle();
}
/** The answer to the oldest save still out. */
async function answer(how: "land" | "fail" = "land"): Promise<void> {
  held.shift()![how]();
  await idle();
}
/** Answers every save from here on at once, the ones out first. */
async function release(): Promise<void> {
  holding = false;
  while (held.length) await answer();
  await idle(5000); // past the autosave and the retry after an I/O failure
}
async function press(key: string, target: EventTarget = document.body): Promise<void> {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  await idle();
}
async function stay(): Promise<void> {
  await at("save-wait-stay").trigger("click");
  await idle();
}

beforeEach(() => {
  vi.useFakeTimers();
  handlers.clear();
  calls.length = 0;
  disk = new Map([
    ["a.md", "a"],
    ["b.md", "b"],
    ["c.md", "c"],
  ]);
  held = [];
  holding = true;
  replies = {
    read_file: ({ path }: never) => Promise.resolve({ path, text: disk.get(path), hash: "h0", mtime_ms: 0 }),
    note_opened: () => Promise.resolve(),
    note_closed: () => Promise.resolve(),
    save_patch: (args: never) => {
      const { path, patches } = args as { path: string; patches: Patch[] };
      return save(path, () => apply(path, patches));
    },
    write_file: (args: never) => {
      const { path, text } = args as { path: string; text: string };
      return save(path, () => disk.set(path, text), true);
    },
    choose_vault: () => Promise.resolve(null),
    flush_ack: () => Promise.resolve(),
  };
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(async () => {
  holding = false;
  for (const save of held.splice(0)) save.land();
  wrapper.unmount();
  await idle(5000);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const MESSAGE = "Saving before switching vaults\u2026";
const LINE = "vault not switched yet: still saving a.md";
const SAVED_NOW = "a.md is saved now. Choose Open vault\u2026 again to switch.";
const NOTE_MESSAGE = "Saving a.md before opening b.md\u2026";
const NOTE_LINE = "b.md not opened yet: still saving a.md";
const NOTE_SAVED_NOW = "a.md is saved now. Choose b.md again to open it.";
const NOT_OPENED = "not opened: the current note has changes that could not be saved yet";
const NEVER = "If the save never finishes, copy the text before closing Serat: closing discards it.";

describe("a switch that waits for a save", () => {
  const waiting = async (ms = 0) => {
    await start();
    await type("!");
    await openVault();
    await idle(ms);
  };
  const dialogs = () => sent("choose_vault").length;

  it("says nothing under 500 ms, the strip message at 500 ms, and the line in its place at 2 s", async () => {
    await waiting(499);
    expect([said(), lines()]).toEqual(["", ""]);
    await idle(1);
    expect([said(), lines()]).toEqual([MESSAGE, ""]);
    await idle(1499);
    expect([said(), lines()]).toEqual([MESSAGE, ""]);
    await idle(1);
    expect([said(), lines()]).toEqual(["", LINE]);
    expect(dialogs()).toBe(0);
  });

  it("the panel has the line, the words and one button, as a non-modal dialog that holds the focus", async () => {
    await waiting(2000);
    expect(panelHasFocus()).toBe(true);
    expect(panel().attributes()).toMatchObject({ role: "dialog", "aria-modal": "false", tabindex: "-1" });
    expect(panel().attributes("aria-labelledby")).toBe("switch-refused-line");
    expect(panel().attributes("aria-describedby")).toBe("switch-refused-guidance");
    expect(panel().get("#switch-refused-line").text()).toBe(LINE);
    expect(panel().findAll("#switch-refused-guidance p").map((p) => p.text())).toEqual([
      "Serat saves this note before it opens another vault. The save has not finished, so you are still in this vault. If the note is on a removable drive or a network folder, check that it is connected.",
      NEVER,
    ]);
    expect(panel().findAll("button").map((b) => b.text())).toEqual(["Stay in this vault"]);
    expect(spoken()).toBe("");
  });

  it("the line is brass and short as `Still saving` while it is the only one", async () => {
    await waiting(2000);
    expect(wrapper.get(".save-failure-dot").classes()).toContain("pending");
    expect(wrapper.get(".save-failure-short").text()).toBe("Still saving");
  });

  it.each(["land", "fail"] as const)("the editor stays writable, and a save that %ss late loses nothing typed meanwhile", async (how) => {
    await waiting(2000);
    expect(editor().getView().state.readOnly).toBe(false);
    await type("?");
    await answer(how);
    await release();
    expect(editor().getText()).toBe("a!?");
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("untouched, a late success saves what was typed before the dialog opens", async () => {
    await waiting(2000);
    // Typed with no key: a change that no event of the page brought, so the person counts as untouched.
    editor().getView().dispatch({ changes: { from: 2, insert: "?" } });
    await answer();
    expect(dialogs()).toBe(0); // the second save is waited for within the same wait
    await answer();
    expect(dialogs()).toBe(1);
    expect(disk.get("a.md")).toBe("a!?");
    expect([said(), lines()]).toEqual(["", ""]);
  });

  it("a success before 2 s opens the dialog, whatever was typed", async () => {
    await waiting(1999);
    await press("x");
    await type("?");
    await release();
    expect(dialogs()).toBe(1);
    expect(disk.get("a.md")).toBe("a!?");
    expect([said(), lines()]).toEqual(["", ""]);
  });

  it.each([
    ["a key", () => press("x")],
    ["a press outside the panel", async () => void document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }))],
    ["a paste", async () => void document.body.dispatchEvent(new Event("paste", { bubbles: true }))],
  ])("after %s the line shows with the panel closed, is spoken once, and a late success opens no dialog", async (_, touch) => {
    await waiting(100);
    await touch();
    await idle(1900);
    expect(lines()).toBe(LINE);
    expect(panelOpen()).toBe(false);
    expect(panelHasFocus()).toBe(false);
    expect(spoken()).toBe(LINE);
    await release();
    expect(dialogs()).toBe(0);
    expect(said()).toBe(SAVED_NOW);
    expect(lines()).toBe("");
  });

  it("a modifier alone, and Tab in the panel, leave the person untouched", async () => {
    await waiting(100);
    await press("Shift");
    await idle(1900);
    expect(panelHasFocus()).toBe(true);
    await press("Tab", panel().element);
    await release();
    expect(dialogs()).toBe(1);
  });

  it("a late failure, untouched, is the refusal with its panel open", async () => {
    await waiting(2000);
    await answer("fail");
    expect(lines().split("\n")[0]).toBe("vault not switched: a.md is not saved");
    expect(panelOpen()).toBe(true);
    expect(at("save-wait-stay").exists()).toBe(false);
    expect(dialogs()).toBe(0);
    await release();
    expect(disk.get("a.md")).toBe("a!");
  });

  it("a late failure after other keys is the refusal's line, its panel closed, spoken once", async () => {
    await waiting(2000);
    await press("x");
    await answer("fail");
    expect(lines().split("\n")[0]).toBe("vault not switched: a.md is not saved");
    expect(panelOpen()).toBe(false);
    expect(spoken()).toBe("vault not switched: a.md is not saved");
    expect(dialogs()).toBe(0);
    await release();
    expect(disk.get("a.md")).toBe("a!");
  });

  it("*Stay in this vault* ends the switch and not the save, and gives the editor the focus", async () => {
    await waiting(2000);
    await type("?");
    await stay();
    expect([said(), lines()]).toEqual(["", ""]);
    expect(editor().getView().hasFocus).toBe(true);
    expect(store.openNote).toBe("a.md");
    expect(held).toHaveLength(1);
    await release();
    expect(dialogs()).toBe(0);
    expect(said()).toBe("");
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("*Stay* under a save that then fails: no refusal, and the text is saved by the next try", async () => {
    await waiting(2000);
    await type("?");
    await stay();
    await answer("fail");
    expect(lines()).not.toContain("vault not switched");
    await release();
    expect(dialogs()).toBe(0);
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("*Open vault…* after *Stay* is a new attempt with the same times, on the same save", async () => {
    await waiting(2000);
    await stay();
    await openVault();
    await idle(499);
    expect([said(), lines()]).toEqual(["", ""]);
    await idle(1);
    expect(said()).toBe(MESSAGE);
    await idle(1500);
    expect(lines()).toBe(LINE);
    expect(held).toHaveLength(1);
    await release();
    expect(dialogs()).toBe(1); // the abandoned attempt opens none of its own
  });

  it.each([100, 1000, 2500])("*Open vault…* again after %i ms shows the line and focuses the panel, with no second save", async (ms) => {
    await waiting(ms);
    await openVault();
    expect(lines()).toBe(LINE);
    expect(panelHasFocus()).toBe(true);
    expect(held).toHaveLength(1);
    await release();
    expect(dialogs()).toBe(1);
  });

  it("Esc closes the panel only: the wait goes on, and the line reopens it", async () => {
    await waiting(2000);
    await panel().trigger("keydown", { key: "Escape" });
    await idle();
    expect(panelOpen()).toBe(false);
    expect(editor().getView().hasFocus).toBe(true);
    expect(lines()).toBe(LINE);
    await at("save-failure-toggle").trigger("click");
    expect(panelOpen()).toBe(true);
    expect(at("save-wait-stay").exists()).toBe(true);
    await release();
    expect(lines()).toBe("");
  });

  it("the line comes after a `last changes lost` line and before the others", async () => {
    // A save that failed: its own line, under the wait's.
    await start();
    await type("!");
    await idle(1000);
    await answer("fail");
    await idle(1800);
    await openVault();
    await idle(2000);
    const all = lines().split("\n");
    expect(all[0]).toBe(LINE);
    expect(all.length).toBeGreaterThan(1);
    expect(wrapper.get(".save-failure-dot").classes()).not.toContain("pending");
    await release();
    expect(disk.get("a.md")).toBe("a!");
  });

  describe("a choice that needs no save does not give the switch up: it counts as something else done", () => {
    beforeEach(() => {
      replies.read_file = ({ path }: never) =>
        path === "d.md"
          ? Promise.reject({ kind: "not_local", path, size: 3 })
          : Promise.resolve({ path, text: disk.get(path), hash: "h0", mtime_ms: 0 });
    });
    it.each([
      ["a file for the viewer", "p.png"],
      ["an online-only note not yet downloaded", "d.md"],
      ["the note already open", "a.md"],
    ])("%s", async (_, path) => {
      await waiting(100);
      await choose(path);
      await idle(400);
      expect(said()).toBe(MESSAGE);
      await idle(1500);
      expect(lines()).toContain(LINE);
      expect(panelHasFocus()).toBe(false);
      await release();
      expect(dialogs()).toBe(0);
      expect(said()).toBe(SAVED_NOW);
      expect(disk.get("a.md")).toBe("a!");
    });

    it.each(["p.png", "d.md", "a.md"])("%s chosen with the line up leaves it up", async (path) => {
      await waiting(2000);
      await choose(path);
      expect(lines()).toContain(LINE);
      await release();
      expect(dialogs()).toBe(0);
      expect(said()).toBe(SAVED_NOW);
    });
  });

  it("a note with nothing unsaved goes to the dialog with nothing said", async () => {
    await start();
    await openVault();
    expect(dialogs()).toBe(1);
    await idle(3000);
    expect([said(), lines()]).toEqual(["", ""]);
  });
});

describe("another note that waits for a save", () => {
  const waiting = async (ms = 0, keepFocus = false) => {
    await start();
    await type("!");
    await choose("b.md", keepFocus);
    await idle(ms);
  };
  const shown = () => [store.openNote, editor().getText()];

  it("says nothing under 500 ms, the message at 500 ms, and the line in its place at 2 s", async () => {
    await waiting(499);
    expect([said(), lines()]).toEqual(["", ""]);
    await idle(1);
    expect([said(), lines()]).toEqual([NOTE_MESSAGE, ""]);
    await idle(1500);
    expect([said(), lines()]).toEqual(["", NOTE_LINE]);
    expect(shown()).toEqual(["a.md", "a!"]);
  });

  it("the panel has the words and *Stay on this note*, and holds the focus", async () => {
    await waiting(2000);
    expect(panelHasFocus()).toBe(true);
    expect(panel().findAll("#switch-refused-guidance p").map((p) => p.text())).toEqual([
      "Serat saves the note you are in before it opens another. The save has not finished, so a.md is still open. If it is on a removable drive or a network folder, check that it is connected.",
      NEVER,
    ]);
    expect(panel().findAll("button").map((b) => b.text())).toEqual(["Stay on this note"]);
  });

  it("*Stay on this note*: the other never opens, the editor has the focus, the save goes on", async () => {
    await waiting(2000);
    await type("?");
    await stay();
    expect([said(), lines()]).toEqual(["", ""]);
    expect(editor().getView().hasFocus).toBe(true);
    await release();
    expect(shown()).toEqual(["a.md", "a!?"]);
    expect(said()).toBe("");
    expect(disk.get("a.md")).toBe("a!?");
  });

  /** A save already out, and more typed after it: that text's only timer is the one the command cancels. */
  const behindASave = async () => {
    await start();
    await type("!");
    await idle(1000);
    expect(held).toHaveLength(1);
    await type("?");
  };

  it.each([
    ["*Stay on this note*", () => choose("b.md")],
    ["*Stay in this vault*", () => openVault()],
  ])("%s starts the save timers again: what was typed goes out with no other key", async (_, command) => {
    await behindASave();
    await command();
    await idle(2000);
    await stay();
    await answer();
    await release();
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("*Stay* gives the editor the focus also while another line keeps the item in the strip", async () => {
    await waiting(2000);
    for (const handler of handlers.get("note://external-change")!) handler({ payload: { kind: "deleted", path: "a.md", vault_id: "A" } });
    await idle();
    await answer("fail");
    await release();
    holding = true;
    await type("?");
    await choose("b.md");
    await idle(2000);
    await stay();
    expect(editor().getView().hasFocus).toBe(true);
  });

  it("untouched, a late success opens the note", async () => {
    await waiting(2000);
    await release();
    expect(shown()).toEqual(["b.md", "b"]);
    expect([said(), lines()]).toEqual(["", ""]);
    expect(disk.get("a.md")).toBe("a!");
  });

  it.each([
    ["before the line", 100, 1900],
    ["after the line", 2000, 0],
  ])("after typing %s, a late success keeps the note, says to choose again, and saves what was typed", async (_, first, rest) => {
    await waiting(first);
    await press("x");
    await type("?");
    await idle(rest);
    await release();
    expect(shown()).toEqual(["a.md", "a!?"]);
    expect(said()).toBe(NOTE_SAVED_NOW);
    expect(lines()).toBe("");
    expect(disk.get("a.md")).toBe("a!?");
    await choose("b.md");
    expect(shown()).toEqual(["b.md", "b"]);
  });

  it("a success before 2 s opens the note whatever was done meanwhile, and what was typed is saved", async () => {
    await waiting(1000);
    await press("x");
    await type("?");
    await release();
    expect(shown()).toEqual(["b.md", "b"]);
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("a late failure keeps the note and says it was not opened", async () => {
    await waiting(2000);
    await type("?");
    await answer("fail");
    expect(shown()).toEqual(["a.md", "a!?"]);
    expect(lines()).toContain(NOT_OPENED);
    expect(lines()).not.toContain("not opened yet");
    await release();
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("an open that keeps focus in the tree never gives the panel the focus, and speaks the line", async () => {
    await waiting(2000, true);
    expect(lines()).toBe(NOTE_LINE);
    expect(panelOpen()).toBe(false);
    expect(panelHasFocus()).toBe(false);
    expect(spoken()).toBe(NOTE_LINE);
    await release();
    expect(shown()).toEqual(["b.md", "b"]);
  });

  it("the last choice counts: one save, the times from the first, the earlier one never shown", async () => {
    await waiting(400);
    const installed: Array<string | null> = [];
    store.$subscribe(() => installed.push(store.openNote), { flush: "sync" });
    await choose("c.md");
    expect([said(), lines()]).toEqual(["", ""]);
    await idle(100);
    expect(said()).toBe("Saving a.md before opening c.md\u2026");
    await idle(1500);
    expect(lines()).toBe("c.md not opened yet: still saving a.md");
    expect(held).toHaveLength(1);
    await release();
    expect(shown()).toEqual(["c.md", "c"]);
    expect(installed).not.toContain("b.md");
    expect(sent("note_opened").map((a) => a.path)).toEqual(["a.md", "c.md"]);
  });

  it.each([1000, 2500])("a second choice after %i ms shows its line at once and focuses the panel", async (ms) => {
    await waiting(ms);
    await choose("c.md");
    expect(lines()).toBe("c.md not opened yet: still saving a.md");
    expect(panelHasFocus()).toBe(true);
    await release();
    expect(shown()).toEqual(["c.md", "c"]); // nothing done since the latest choice
  });

  it("a second choice that keeps focus shows its line and takes no focus", async () => {
    await waiting(1000);
    await choose("c.md", true);
    expect(lines()).toBe("c.md not opened yet: still saving a.md");
    expect(panelHasFocus()).toBe(false);
  });

  it("choosing the open note again is *Stay on this note*", async () => {
    await waiting(2000);
    await choose("a.md");
    expect([said(), lines()]).toEqual(["", ""]);
    await type("?");
    await release();
    expect(shown()).toEqual(["a.md", "a!?"]);
    expect(disk.get("a.md")).toBe("a!?");
  });

  it("a file for the viewer opens at once and ends the wait", async () => {
    await waiting(2000);
    await choose("p.png");
    expect([said(), lines()]).toEqual(["", ""]);
    expect(wrapper.find(".cm-editor-host").isVisible()).toBe(false);
    await release();
    expect(store.openNote).toBe("a.md");
    expect(said()).toBe("");
    expect(disk.get("a.md")).toBe("a!");
  });

  it("an online-only note ends the wait for the note chosen before it", async () => {
    replies.read_file = ({ path }: never) =>
      path === "d.md"
        ? Promise.reject({ kind: "not_local", path, size: 3 })
        : Promise.resolve({ path, text: disk.get(path), hash: "h0", mtime_ms: 0 });
    await waiting(2000);
    await choose("d.md");
    expect([said(), lines()]).toEqual(["", ""]);
    await release();
    expect(shown()).toEqual(["a.md", "a!"]); // the note chosen before is not opened under the download
    expect(said()).toBe("");
  });

  it("a read that is slow is not a save that is waited for: the times count from the save", async () => {
    let arrive: () => void = () => undefined;
    replies.read_file = ({ path }: never) => {
      const file = { path, text: disk.get(path), hash: "h0", mtime_ms: 0 };
      return path === "b.md" ? new Promise((resolve) => (arrive = () => resolve(file))) : Promise.resolve(file);
    };
    await waiting(3000);
    expect([said(), lines()]).toEqual(["", ""]);
    arrive();
    await idle(499);
    expect(said()).toBe("");
    await idle(1);
    expect(said()).toBe(NOTE_MESSAGE);
  });

  it("a note chosen while a switch waits gives the switch up: the last choice counts", async () => {
    await start();
    await type("!");
    await openVault();
    await idle(2000);
    await choose("b.md");
    await idle(2000);
    expect(lines()).toBe(NOTE_LINE);
    await release();
    expect(sent("choose_vault")).toHaveLength(0);
    expect(disk.get("a.md")).toBe("a!");
  });

  it("*Open vault…* replaces the wait with its own, and the note chosen is not opened", async () => {
    await waiting(2000);
    await openVault();
    expect(lines()).not.toContain("b.md");
    await idle(500);
    expect(said()).toBe(MESSAGE);
    await idle(1500);
    expect(lines()).toBe(LINE);
    expect(held).toHaveLength(1);
    await release();
    expect(shown()).toEqual(["a.md", "a!"]);
    expect(sent("choose_vault")).toHaveLength(1);
  });

  it.each(["land", "fail"] as const)("a deleted note being recreated is waited for in the same way: a late %s", async (how) => {
    await start();
    await type("!");
    for (const handler of handlers.get("note://external-change")!) handler({ payload: { kind: "deleted", path: "a.md", vault_id: "A" } });
    disk.delete("a.md");
    await idle();
    void editor().triggerSave();
    await choose("b.md");
    await idle(2000);
    expect(lines()).toContain(NOTE_LINE);
    await type("?");
    await answer(how);
    await release();
    expect(editor().getText() === "a!?" || disk.get("a.md") === "a!?").toBe(true);
    if (how === "fail") expect(shown()).toEqual(["a.md", "a!?"]);
    else expect(disk.get("a.md")).toBe("a!?");
  });
});

describe("the review of 1af6976, and the later choice that wins over an earlier one", () => {
  /** `read_file` of one path waits for the test; every other path answers. */
  function slow(path: string) {
    const read = { arrive: () => undefined as void, fail: () => undefined as void };
    replies.read_file = (args: never) => {
      const p = (args as { path: string }).path;
      const file = { path: p, text: disk.get(p), hash: "h0", mtime_ms: 0 };
      if (p !== path) return Promise.resolve(file);
      return new Promise((resolve, reject) => {
        read.arrive = () => void resolve(file);
        read.fail = () => void reject({ kind: "io", path: p, message: "x" });
      });
    };
    return read;
  }
  /** `d.md` is online only until `hydrate` is answered. */
  function onlineOnly() {
    const cloud = { arrive: () => undefined as void };
    let local = false;
    disk.set("d.md", "d");
    replies.read_file = (args: never) => {
      const p = (args as { path: string }).path;
      if (p === "d.md" && !local) return Promise.reject({ kind: "not_local", path: p, size: 1 });
      return Promise.resolve({ path: p, text: disk.get(p), hash: "h0", mtime_ms: 0 });
    };
    replies.hydrate = () =>
      new Promise((resolve) => {
        cloud.arrive = () => {
          local = true;
          resolve({ path: "d.md", size: 1 });
        };
      });
    replies.hydrate_cancel = () => Promise.resolve();
    return cloud;
  }
  async function listed(path: string) {
    wrapper.findComponent(NotLocalFiles).vm.$emit("open", path, 1);
    await idle();
  }
  const pane = () => at("online-only").exists();
  const dialogs = () => sent("choose_vault").length;
  const shown = () => [store.openNote, editor().getText()];

  it("B1: a row of the online-only list ends the wait for the note chosen before it", async () => {
    onlineOnly();
    await start();
    await type("!");
    await choose("b.md");
    await idle(2000);
    await listed("d.md");
    expect([said(), lines()]).toEqual(["", ""]);
    await release();
    expect(store.openNote).toBe("a.md");
    expect(pane()).toBe(true);
  });

  it("B1: so does the viewer's Download", async () => {
    onlineOnly();
    await start();
    await type("!");
    await choose("p.png");
    await choose("b.md");
    await idle(2000);
    wrapper.findComponent(ViewerHost).vm.$emit("download", "p.png", 1);
    await idle();
    expect([said(), lines()]).toEqual(["", ""]);
    await release();
    expect(store.openNote).toBe("a.md");
    expect(pane()).toBe(true);
  });

  it.each(["tree", "list"])("S1: a downloaded note that waits, chosen again from the %s, is still opened", async (from) => {
    const cloud = onlineOnly();
    await start();
    await type("!");
    await choose("d.md");
    cloud.arrive();
    await idle(2000);
    if (from === "tree") await choose("d.md");
    else await listed("d.md");
    await release();
    expect(shown()).toEqual(["d.md", "d"]);
    expect(pane()).toBe(false);
  });

  it("S2: after *Stay on this note*, a late refusal of a changed file is said", async () => {
    let refuse: () => void = () => undefined;
    replies.save_patch = () =>
      new Promise((_, reject) => (refuse = () => reject({ kind: "stale_hash", path: "a.md", current_hash: "h9" })));
    replies.request_external_diff = () => Promise.reject({ kind: "stale_hash", path: "a.md", current_hash: "h9" });
    await start();
    await type("!");
    await choose("b.md");
    await idle(2000);
    await stay();
    await idle(2000);
    refuse();
    await idle();
    expect(at("external-conflict").exists()).toBe(true);
  });

  it("S3: a save that fails early takes no focus from someone typing", async () => {
    await start();
    await type("!");
    await openVault();
    await press("x");
    await idle(1000);
    await answer("fail");
    expect(panelOpen()).toBe(false);
    expect(panelHasFocus()).toBe(false);
  });

  it("S4: a note that arrives with the folder dialog open does not let a second one open", async () => {
    const read = slow("b.md");
    replies.choose_vault = () => new Promise(() => {});
    await start();
    await type("!");
    await openVault();
    await choose("b.md");
    await answer();
    expect(dialogs()).toBe(1);
    await type("?");
    read.arrive();
    await idle();
    await openVault();
    await release(); // a second dialog would open once the text is saved
    expect(dialogs()).toBe(1);
  });

  it.each([
    ["arrives", false],
    ["fails", false],
    ["arrives", true],
    ["fails", true],
  ] as const)("*Open vault…* gives up a note being read, which %s later (chosen again: %s)", async (end, again) => {
    const read = slow("b.md");
    await start();
    await type("!");
    if (again) await openVault();
    await choose("b.md");
    await openVault();
    const before = store.marksText;
    if (end === "arrives") read.arrive();
    else read.fail();
    await idle(2000);
    expect(lines()).toBe(LINE);
    expect(store.marksText).toBe(before);
    expect(shown()).toEqual(["a.md", "a!"]);
    await release();
    expect(dialogs()).toBe(1);
    expect(shown()).toEqual(["a.md", "a!"]);
  });

  it("*Open vault…* gives up a download, cancels it and closes its pane", async () => {
    const cloud = onlineOnly();
    await start();
    await type("!");
    await choose("d.md");
    expect(pane()).toBe(true);
    await openVault();
    expect(pane()).toBe(false);
    expect(sent("hydrate_cancel")).toHaveLength(1);
    cloud.arrive();
    await idle(2000);
    expect(lines()).toBe(LINE);
    expect(shown()).toEqual(["a.md", "a!"]);
    await release();
    expect(dialogs()).toBe(1);
    expect(shown()).toEqual(["a.md", "a!"]);
  });

  it("a note given up from the quick switcher does not take the focus from the panel when it arrives", async () => {
    const read = slow("b.md");
    await start();
    await type("!");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "o", ctrlKey: true, bubbles: true }));
    await idle();
    wrapper.findComponent(QuickSwitcher).vm.$emit("open", { path: "b.md", newTab: false, heading: null });
    await idle();
    await openVault();
    await idle(2000);
    expect(panelHasFocus()).toBe(true);
    read.arrive();
    await idle();
    expect(panelHasFocus()).toBe(true);
  });
});

// The join with following a link (#439): a followed link is a choice like a row in the tree.
describe("a followed link and the waiting save", () => {
  const follow = async (path: string, subpath: string | null = null) => {
    wrapper.findComponent(CodeMirrorEditor).vm.$emit("open-note", path, subpath);
    await idle();
  };
  const shown = () => [store.openNote, editor().getText()];
  const caretLine = () => {
    const state = editor().getView().state as unknown as {
      selection: { main: { head: number } };
      doc: { lineAt(at: number): { text: string } };
    };
    return state.doc.lineAt(state.selection.main.head).text;
  };

  it("waits as a row does, and lands at its heading when the save returns", async () => {
    disk.set("b.md", "b\n\n## There\nx");
    await start();
    await type("!");
    await follow("b.md", "There");
    await idle(500);
    expect(said()).toBe(NOTE_MESSAGE);
    await idle(1500);
    expect(lines()).toContain(NOTE_LINE);
    await stay();
    await release();
    expect(shown()).toEqual(["a.md", "a!"]);
    holding = true;
    await type("?");
    await follow("b.md", "There");
    await release();
    expect(shown()).toEqual(["b.md", "b\n\n## There\nx"]);
    expect(caretLine()).toBe("## There");
  });

  it.each(["link then row", "row then link"])("the later choice wins: %s", async (order) => {
    await start();
    await type("!");
    if (order === "link then row") {
      await follow("b.md");
      await choose("c.md");
    } else {
      await choose("b.md");
      await follow("c.md");
    }
    await release();
    expect(shown()).toEqual(["c.md", "c"]);
  });

  it("to a heading of the note in the editor: the wait ends, and the caret lands there", async () => {
    disk.set("a.md", "a\n\n## Here\nx");
    await start();
    await type("!");
    await choose("b.md");
    await idle(2000);
    await follow("a.md", "Here");
    expect([said(), lines()]).toEqual(["", ""]);
    expect(caretLine()).toBe("## Here");
    await release();
    expect(shown()).toEqual(["a.md", "a\n\n## Here\nx!"]);
  });

  it("to a file for the viewer: the wait ends and the viewer has the focus", async () => {
    await start();
    await type("!");
    await choose("b.md");
    await idle(2000);
    await follow("p.png");
    expect([said(), lines()]).toEqual(["", ""]);
    expect(wrapper.findComponent(ViewerHost).element.contains(document.activeElement)).toBe(true);
    await release();
    expect(store.openNote).toBe("a.md");
  });

  it("is given up by *Open vault…* while its note is being read, and takes no focus when it arrives", async () => {
    let arrive: () => void = () => undefined;
    replies.read_file = (args: never) => {
      const path = (args as { path: string }).path;
      const file = { path, text: disk.get(path), hash: "h0", mtime_ms: 0 };
      return path === "b.md" ? new Promise((resolve) => (arrive = () => resolve(file))) : Promise.resolve(file);
    };
    await start();
    await type("!");
    await follow("b.md");
    await openVault();
    await idle(2000);
    expect(panelHasFocus()).toBe(true);
    arrive();
    await idle();
    expect(panelHasFocus()).toBe(true);
    await release();
    expect(shown()).toEqual(["a.md", "a!"]);
    expect(sent("choose_vault")).toHaveLength(1);
  });

  it.each(["*Stay on this note*", "*Open vault…*"])("a link still being resolved is dropped by %s", async (by) => {
    let answer: () => void = () => undefined;
    replies.resolve_links = (args: never) =>
      new Promise((resolve) => {
        const { targets } = args as { targets: string[] };
        answer = () => resolve(targets.map((target) => ({ target, path: "c.md", subpath_found: null, via: "index" })));
      });
    disk.set("a.md", "[[c]]");
    await start();
    await type("!");
    if (by === "*Stay on this note*") {
      await choose("b.md");
      await idle(2000);
    }
    const view = editor().getView() as unknown as { dispatch(s: unknown): void; contentDOM: HTMLElement };
    view.dispatch({ selection: { anchor: 2 } });
    view.contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    await idle();
    if (by === "*Stay on this note*") await stay();
    else await openVault();
    answer();
    await idle();
    await release();
    expect(shown()).toEqual(["a.md", "[[c]]!"]);
    expect(sent("read_file").map((a) => a["path"])).not.toContain("c.md");
  });
});

// Task #411 (NFR-REL-01, NFR-USE-02, FR-VLT-04, US-06; ADR-0015, ADR-0016; editor.md, "The not-saved line"): a save
// refused because the file changed. Unsaved text always has something standing that says so, and one line, not two.
describe("a save refused because the file changed on disk", () => {
  const STALE_A = { kind: "stale_hash", path: "a.md", current_hash: "h9" };
  const report = async (payload: object) => {
    for (const handler of handlers.get("note://external-change")!) handler({ payload: { vault_id: "A", path: "a.md", ...payload } });
    await idle();
  };
  const notice = () => (at("external-notice").exists() ? at("external-notice").text() : "");
  const compare = () => at("blocked-compare");
  const spokenFailure = () => at("save-failure-live").text();
  /** The difference question, answered when the test says. */
  function question() {
    const q = { answer: (_: unknown) => {}, refuse: (_: unknown) => {} };
    replies.request_external_diff = () =>
      new Promise((resolve, reject) => {
        q.answer = resolve;
        q.refuse = reject;
      });
    return q;
  }
  async function refused(diff?: () => Promise<unknown>) {
    replies.save_patch = () => Promise.reject(STALE_A);
    replies.request_external_diff = diff ?? (() => Promise.reject({ kind: "io", path: "a.md", message: "x" }));
    await start();
    await type("!");
    await idle(1000);
  }

  it("with no difference to show: the line with *Compare* alone, and said once", async () => {
    await refused();
    expect(at("save-blocked").exists()).toBe(true);
    expect(at("save-failure-toggle").exists()).toBe(false);
    expect(spokenFailure()).toBe("Not saved. The status bar says why.");
  });

  it("once a conflict explains it, the line with *Compare* goes and the card\u2019s line is back", async () => {
    await refused();
    await report({ kind: "changed", base_hash: "h0", new_hash: "h9", edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 1 }, insert: "X" }, { from: { line: 0, col: 1 }, to: { line: 0, col: 1 }, insert: "Y" }], whole: false });
    expect(at("external-conflict").exists()).toBe(true);
    expect(at("save-blocked").exists()).toBe(false);
    expect(lines()).toContain("see the notice on the note");
  });

  it("then deleted: the deletion\u2019s notice stands and nothing of *Compare* is left, with the focus back", async () => {
    await refused();
    (compare().element as HTMLElement).focus();
    await report({ kind: "deleted" });
    expect(at("save-blocked").exists()).toBe(false);
    expect(notice()).toContain("deleted on disk");
    expect(editor().getView().hasFocus).toBe(true);
    await idle(10_000);
    expect(notice()).toContain("deleted on disk");
  });

  it("deleted while the difference is out, which then fails: no *Compare* under the deletion\u2019s notice", async () => {
    replies.save_patch = () => Promise.reject(STALE_A);
    const q = question();
    await start();
    await type("!");
    await idle(1000);
    await report({ kind: "deleted" });
    q.refuse({ kind: "io", path: "a.md", message: "x" });
    await idle();
    expect(notice()).toContain("deleted on disk");
    expect(at("save-blocked").exists()).toBe(false);
  });

  it("a passing message cannot take the deletion\u2019s place", async () => {
    await refused();
    await report({ kind: "deleted" });
    replies.read_file = () => Promise.reject({ kind: "not_found", path: "a.md" });
    await (editor() as unknown as { compareWithDisk(): Promise<void> }).compareWithDisk();
    await idle();
    expect(notice()).toContain("deleted on disk");
    await idle(10_000);
    expect(notice()).toContain("deleted on disk");
  });

  it("a vault switch waits for the difference before it names a cause: a conflict", async () => {
    replies.save_patch = () => Promise.reject(STALE_A);
    const q = question();
    await start();
    await type("!");
    await openVault();
    await idle(400);
    expect(panelOpen()).toBe(false); // nothing is refused while the question is out
    q.refuse(STALE_A);
    await idle();
    expect(panel().text()).toContain("Choose a version in the notice on the note");
    expect(panel().text()).not.toContain("Serat could not save it");
    expect(sent("choose_vault")).toHaveLength(0);
  });

  it("a difference that merges lets the switch go on, with the merged text saved", async () => {
    let refusals = 1;
    replies.save_patch = (args: never) => {
      if (refusals-- > 0) return Promise.reject(STALE_A);
      const { path, patches } = args as { path: string; patches: Patch[] };
      apply(path, patches);
      return Promise.resolve(answered(path));
    };
    const q = question();
    disk.set("a.md", "a\nb");
    await start();
    await type("!");
    await openVault();
    disk.set("a.md", "X\nb");
    q.answer({ kind: "changed", vault_id: "A", path: "a.md", base_hash: "h0", new_hash: "h9", edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 1 }, insert: "X" }], whole: false });
    await idle();
    expect(disk.get("a.md")).toBe("X\nb!");
    expect(sent("choose_vault")).toHaveLength(1);
  });

  it("a difference that never comes: the switch waits 5 s and no longer, and does not call the note unwritable", async () => {
    replies.save_patch = () => Promise.reject(STALE_A);
    question();
    await start();
    await type("!");
    await openVault();
    await idle(4999);
    expect(lines()).toContain(LINE);
    await idle(1);
    expect(panel().text()).toContain("It changed on disk, and Serat is still comparing the two.");
    expect(panel().text()).not.toContain("Serat could not save it");
    expect(sent("choose_vault")).toHaveLength(0);
  });

  it("a difference that never comes: a close is answered at once, as not saved", async () => {
    replies.save_patch = () => Promise.reject(STALE_A);
    question();
    await start();
    await type("!");
    await idle(1000);
    for (const handler of handlers.get("app://closing")!) handler({ payload: { vault_id: "A", deadline_ms: 2000, attempt: 1 } });
    await idle();
    expect(sent("flush_ack")).toEqual([expect.objectContaining({ saved: false })]);
  });

  it("a merge ends the line with *Compare*", async () => {
    disk.set("a.md", "a\nb");
    await refused();
    await report({ kind: "changed", base_hash: "h0", new_hash: "h9", edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 1 }, insert: "X" }], whole: false });
    expect(editor().getText()).toBe("X\nb!");
    expect(at("save-blocked").exists()).toBe(false);
  });

  it("a difference that never comes: the switch says it waits, and *Stay* gives it up", async () => {
    replies.save_patch = () => Promise.reject(STALE_A);
    question();
    await start();
    await type("!");
    await openVault();
    await idle(2000);
    expect(lines()).toContain(LINE);
    await stay();
    expect(sent("choose_vault")).toHaveLength(0);
    expect(editor().getText()).toBe("a!");
  });
});
