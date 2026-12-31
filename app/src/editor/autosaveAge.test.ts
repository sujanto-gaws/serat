// Task #374 (NFR-REL-01, FR-EDT-01, US-07; ADR-0016): typing that never pauses is still saved, at most 2 s
// after the oldest change no save has taken: the clock is 1.8 s, to leave room in that for the write. Text
// that cannot be saved is not retried on that clock.

import { mount, type VueWrapper } from "@vue/test-utils";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { SavePatchArgs } from "@/ipc/generated/SavePatchArgs";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

interface Send {
  path: string;
  text: string;
  at: number;
}

/** What each `save_patch` carried, when, and how many ran at once. */
let sends: Send[] = [];
let running = 0;
let most = 0;
/** How long a save takes, and what it is refused with. */
let saveMs = 0;
let refusal: unknown = null;
let closing: (c: AppClosing) => void = () => {};
let external: (c: ExternalChange) => void = () => {};
let wrapper: VueWrapper | null = null;

const ipc = (): EditorIpcAdapter => ({
  noteOpened: vi.fn().mockResolvedValue(undefined),
  noteClosed: vi.fn().mockResolvedValue(undefined),
  savePatch: vi.fn(async (args: SavePatchArgs) => {
    sends.push({ path: args.path, text: args.patches.map((p) => p.insert).join(""), at: Date.now() });
    most = Math.max(most, (running += 1));
    if (saveMs) await new Promise((resolve) => setTimeout(resolve, saveMs));
    running -= 1;
    if (refusal) throw refusal;
    return { path: args.path, hash: `h${sends.length}`, mtime_ms: 0, bytes: 0 };
  }),
  requestExternalDiff: vi.fn().mockRejectedValue({ kind: "stale_hash", path: "a.md", current_hash: "x" }),
  rebaseBuffer: vi.fn().mockResolvedValue([]),
  readFile: vi.fn(),
  writeFile: vi.fn(),
  onExternalChange: vi.fn(async (handler) => ((external = handler), () => undefined)),
  onClosingCancelled: vi.fn().mockResolvedValue(() => undefined),
  onClosing: vi.fn(async (handler) => ((closing = handler), () => undefined)),
  flushAck: vi.fn().mockResolvedValue(undefined),
});

async function open() {
  const adapter = ipc();
  wrapper = mount(CodeMirrorEditor, { props: { ipc: adapter }, attachTo: document.body });
  const root = (wrapper.find(".cm-editor-host").element as HTMLElement).shadowRoot!;
  const view = EditorView.findFromDOM(root.querySelector(".cm-content") as HTMLElement)!;
  const api = wrapper.vm as unknown as {
    getText(): string;
    loadNote(t: string, p: string, h: string): Promise<boolean>;
    undo(): unknown;
    closeNote(): void;
    thaw(): void;
    triggerSave(): Promise<unknown>;
  };
  await api.loadNote("", "a.md", "h0");
  return { view, api, adapter };
}

/** One character at the end, as typing does. */
const key = (view: EditorView, userEvent = "input.type") => {
  const at = view.state.doc.length;
  view.dispatch({ changes: { from: at, insert: "k" }, selection: { anchor: at + 1 }, userEvent });
};
/** A key every 200 ms, never the second of quiet the idle save waits for. */
async function typeFor(view: EditorView, ms: number): Promise<void> {
  for (let t = 0; t < ms; t += 200) {
    key(view);
    await vi.advanceTimersByTimeAsync(200);
  }
}
const sent = () => sends.reduce((n, s) => n + s.text.length, 0);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(0);
  sends = [];
  running = most = saveMs = 0;
  refusal = null;
});
afterEach(async () => {
  refusal = null;
  wrapper?.unmount();
  wrapper = null;
  await vi.runOnlyPendingTimersAsync();
  vi.useRealTimers();
});

describe("a save at least every 2 s of typing", () => {
  it("has sent every key within 2 s of it, over 10 s without a pause", async () => {
    const { view } = await open();
    for (let t = 0; t < 10_000; t += 200) {
      key(view);
      await vi.advanceTimersByTimeAsync(200);
      // Keys typed at 0, 200, ... : those 2 s old or more are on their way.
      const due = Math.max(0, Math.floor((Date.now() - 2000) / 200) + 1);
      expect(sent(), `at ${Date.now()} ms`).toBeGreaterThanOrEqual(due);
    }
    expect(sends.map((s) => s.at)).toEqual([1800, 3600, 5400, 7200, 9000]);
  });

  it("is not put off by a thaw while the clock runs", async () => {
    const { view, api } = await open();
    await typeFor(view, 1600);
    api.thaw(); // a folder dialog cancelled before anything froze
    await typeFor(view, 600);
    expect(sends.map((s) => s.at)).toEqual([1800]);
  });

  it("counts from a key typed while a save runs, not from that save's end", async () => {
    saveMs = 1500;
    const { view } = await open();
    await typeFor(view, 8000); // the first save runs from 1800 to 3300
    expect(sends.slice(0, 3).map((s) => s.at)).toEqual([1800, 3600, 5400]);
  });

  it("runs one save at a time, the next as soon as a save that outlasts the limit ends", async () => {
    saveMs = 3000;
    const { view } = await open();
    await typeFor(view, 12_000);
    expect(sends.slice(0, 3).map((s) => s.at)).toEqual([1800, 4800, 7800]);
    expect(most).toBe(1);
  });

  it("leaves the document, caret, history and a composition as they were", async () => {
    const { view, api } = await open();
    view.contentDOM.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    key(view, "input.type.compose");
    await vi.advanceTimersByTimeAsync(800);
    key(view, "input.type.compose");
    await vi.advanceTimersByTimeAsync(800);
    key(view, "input.type.compose");
    expect(view.compositionStarted).toBe(true);
    await vi.advanceTimersByTimeAsync(150); // the completion source has had its turn; the save has not
    expect(sends).toHaveLength(0);
    const state = view.state;
    await vi.advanceTimersByTimeAsync(100); // past 1800, short of the idle save
    expect(sends).toHaveLength(1);
    expect(view.state).toBe(state); // no transaction at all
    expect(view.compositionStarted).toBe(true);
    api.undo();
    expect(api.getText().length).toBeLessThan(3);
  });

  it("is not restarted by the save command or blur, which take what is waiting", async () => {
    const { view, api } = await open();
    await typeFor(view, 1000);
    await api.triggerSave();
    expect(sends.map((s) => s.at)).toEqual([1000]);
    await typeFor(view, 3000); // the clock runs again from the first key after it
    expect(sends.map((s) => s.at)).toEqual([1000, 2800]);
  });
});

describe("text that cannot be saved is not retried on the clock", () => {
  it.each([
    ["a refused save", { kind: "line_endings_would_fuse", path: "a.md" }],
    ["a stale base and the conflict it opens", { kind: "stale_hash", path: "a.md", current_hash: "x" }],
    ["a patch the file cannot take", { kind: "invalid_patch", message: "out of range" }],
    ["a file that may not be written", { kind: "not_writable", path: "a.md" }],
    ["a failure of no known kind", new Error("transport")],
  ])("sends once, then nothing while typing goes on: %s", async (_name, error) => {
    refusal = error;
    const { view, adapter } = await open();
    await typeFor(view, 10_000);
    expect(adapter.savePatch).toHaveBeenCalledTimes(1);
  });

  it("tries a write that failed with an I/O error again, within 2 s of the next change", async () => {
    refusal = { kind: "io", message: "busy" };
    const { view, api } = await open();
    await typeFor(view, 2200); // the send at 1800 fails
    refusal = null;
    await typeFor(view, 2200); // the next change was at 1800
    expect(sends.map((s) => s.at)).toEqual([1800, 3600]);
    expect(sends[1].text).toBe(api.getText().slice(0, 18)); // everything, the failed keys included
  });

  it("tries a write that goes on failing no more than once every 1.8 s", async () => {
    refusal = { kind: "io", message: "full" };
    const { view } = await open();
    await typeFor(view, 10_000);
    expect(sends.map((s) => s.at)).toEqual([1800, 3600, 5400, 7200, 9000]);
  });

  it("starts again once a save has gone through", async () => {
    refusal = { kind: "not_writable", path: "a.md" };
    const { view } = await open();
    await typeFor(view, 3000);
    refusal = null;
    await vi.advanceTimersByTimeAsync(1000); // the idle save
    expect(sends).toHaveLength(2);
    await typeFor(view, 3000);
    expect(sends).toHaveLength(3);
  });

  it("saves nothing into a note deleted on disk", async () => {
    const { view, adapter } = await open();
    key(view);
    external({ kind: "deleted", vault_id: "v", path: "a.md" });
    await typeFor(view, 10_000);
    expect(adapter.savePatch).not.toHaveBeenCalled();
    expect(adapter.writeFile).not.toHaveBeenCalled();
  });

  it("saves nothing over a change that conflicts with what is typed", async () => {
    const { view, api, adapter } = await open();
    await api.loadNote("base\n", "c.md", "c0");
    view.dispatch({ changes: { from: 0, to: 4, insert: "mine" } });
    external({
      kind: "changed",
      vault_id: "v",
      path: "c.md",
      base_hash: "c0",
      new_hash: "c1",
      edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 4 }, insert: "theirs" }],
      whole: false,
    });
    await typeFor(view, 10_000);
    expect(adapter.savePatch).not.toHaveBeenCalled();
  });

  it("does not try again after a close flush that failed", async () => {
    const { view, adapter } = await open();
    key(view);
    refusal = { kind: "io", message: "full" };
    closing({ vault_id: "v-close", deadline_ms: 2000, attempt: 1 });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(adapter.savePatch).toHaveBeenCalledTimes(1);
  });
});

describe("unsaved text after an I/O failure", () => {
  const io = { kind: "io", message: "busy" };

  it("is tried again 1.8 s on with nothing more typed, and saved", async () => {
    refusal = io;
    const { view, api } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(1100); // the idle save fails
    refusal = null;
    await vi.advanceTimersByTimeAsync(5000);
    expect(sends.map((s) => s.at)).toEqual([1000, 2800]);
    expect(sends[1].text).toBe(api.getText());
  });

  it("goes on being tried, once every 1.8 s", async () => {
    refusal = io;
    const { view } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(9500);
    expect(sends.map((s) => s.at)).toEqual([1000, 2800, 4600, 6400, 8200]);
  });

  it("counts the next 1.8 s from the failure of a slow save, not from a key typed while it ran", async () => {
    saveMs = 3000;
    refusal = io;
    const { view } = await open();
    await typeFor(view, 12_200);
    expect(sends.map((s) => s.at)).toEqual([1800, 6600, 11_400]);
  });

  it("includes what was typed during a slow save that failed before a pause", async () => {
    saveMs = 3000;
    refusal = io;
    const { view, api } = await open();
    await typeFor(view, 3600); // a send at 1800; the idle save at 4400 only queues behind it
    await vi.advanceTimersByTimeAsync(1500); // it fails at 4800
    refusal = null;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(sends.map((s) => s.at)).toEqual([1800, 6600]);
    expect(sends[1].text).toBe(api.getText());
  });

  it("is tried again when the save that failed was one queued behind another", async () => {
    saveMs = 1500;
    const { view, api } = await open();
    await typeFor(view, 2400); // 1800 to 3300, with the idle save queued behind it
    await vi.advanceTimersByTimeAsync(1000);
    refusal = io; // the queued send, 3300 to 4800, fails
    await vi.advanceTimersByTimeAsync(1600);
    refusal = null;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(sends.map((s) => s.at)).toEqual([1800, 3300, 6600]);
    expect(sends[2].text).toBe(api.getText().slice(sends[0].text.length));
  });

  it("is tried again after a note switch that it stopped", async () => {
    refusal = io;
    const { view, api } = await open();
    key(view);
    expect(await api.loadNote("", "b.md", "b0")).toBe(false);
    refusal = null;
    await vi.advanceTimersByTimeAsync(2000);
    expect(sends.map((s) => [s.path, s.at])).toEqual([
      ["a.md", 0],
      ["a.md", 1800],
    ]);
  });

  it("is tried again when a vault switch is called off after its flush failed", async () => {
    refusal = io;
    const { view, api } = await open();
    key(view);
    closing({ vault_id: "v-called-off", deadline_ms: 2000, attempt: 1 });
    await vi.advanceTimersByTimeAsync(100);
    refusal = null;
    api.thaw();
    await vi.advanceTimersByTimeAsync(2000);
    expect(sends.map((s) => s.at)).toEqual([0, 1900]);
  });

  it("is not tried once the note is deleted on disk", async () => {
    refusal = io;
    const { view, adapter } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(1100);
    external({ kind: "deleted", vault_id: "v", path: "a.md" });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(adapter.savePatch).toHaveBeenCalledTimes(1);
    expect(adapter.writeFile).not.toHaveBeenCalled();
  });

  it("is still saved when the editor was unmounted while the failing save ran", async () => {
    saveMs = 500;
    refusal = io;
    const { view, api } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(1100); // the idle save is running
    key(view);
    const all = api.getText();
    wrapper!.unmount();
    wrapper = null;
    await vi.advanceTimersByTimeAsync(500); // it fails; the keys queued behind it are still unsent
    refusal = null;
    await vi.advanceTimersByTimeAsync(3000);
    expect(sends.at(-1)!.text).toBe(all);
    expect(sends).toHaveLength(2);
  });

  it("from a closed note does not set back the next note's clock", async () => {
    saveMs = 3000;
    refusal = io;
    const { view, api } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(1100); // a's idle save runs from 1000 to 4000
    api.closeNote();
    await api.loadNote("", "b.md", "b0");
    await vi.advanceTimersByTimeAsync(1400);
    const from = Date.now();
    await typeFor(view, 1600);
    refusal = null;
    await typeFor(view, 800);
    expect(sends.filter((s) => s.path === "b.md").map((s) => s.at - from)).toEqual([1800]);
  });

  it("is not tried by a buffer that has been closed", async () => {
    saveMs = 500;
    refusal = io;
    const { view, api, adapter } = await open();
    key(view);
    await vi.advanceTimersByTimeAsync(1100);
    api.closeNote();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(adapter.savePatch).toHaveBeenCalledTimes(1);
  });
});

describe("after a refusal is reconciled", () => {
  it("saves on the clock again once an outside change has been adopted", async () => {
    refusal = { kind: "line_endings_would_fuse", path: "c.md" };
    const { view, api } = await open();
    await api.loadNote("base\nend\n", "c.md", "c0");
    await typeFor(view, 2200);
    expect(sends).toHaveLength(1);
    refusal = null;
    external({
      kind: "changed",
      vault_id: "v",
      path: "c.md",
      base_hash: "c0",
      new_hash: "c1",
      edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 4 }, insert: "theirs" }],
      whole: false,
    });
    await typeFor(view, 2200);
    expect(sends).toHaveLength(2);
  });
});

describe("no timer outlives its note", () => {
  it("saves only into the note left, whose keys were waiting or typed during its last save", async () => {
    saveMs = 500;
    const { view, api } = await open();
    await typeFor(view, 600);
    const loading = api.loadNote("", "b.md", "b0");
    key(view); // typed while a's flush runs
    await vi.advanceTimersByTimeAsync(10_000);
    expect(await loading).toBe(true);
    expect(sends.map((s) => s.path)).toEqual(["a.md", "a.md"]);
    await typeFor(view, 2600);
    expect(sends.slice(2).map((s) => s.path)).toEqual(["b.md"]);
  });

  it("is not set back by a save the previous vault's note still had to make", async () => {
    saveMs = 3000;
    const { view, api } = await open();
    await typeFor(view, 4400); // a's first save runs from 1800 to 4800, with another queued behind it
    api.closeNote();
    await api.loadNote("", "b.md", "b0");
    const from = Date.now();
    await typeFor(view, 3000); // a's queued save starts meanwhile
    expect(sends.filter((s) => s.path === "b.md").map((s) => s.at - from)).toEqual([1800]);
  });

  it("saves once on unmount and never after", async () => {
    const { view, adapter } = await open();
    await typeFor(view, 600);
    wrapper!.unmount();
    wrapper = null;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(adapter.savePatch).toHaveBeenCalledTimes(1);
  });
});
