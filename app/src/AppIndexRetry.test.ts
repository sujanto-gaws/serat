// *Try again* for an unavailable index (#394; FR-NAV-02, NFR-REL-01, NFR-USE-01; ADR-0015;
// index-state-copy.md, "Index unavailable"): the strip item and its panel, the try from press to its end, the
// palette command, focus, speech and the lines in the panes. Layout is strip-layout.spec.ts's.

import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { invoke } from "@tauri-apps/api/core";
import type { IndexState } from "@/ipc/generated/IndexState";

const handlers = new Map<string, (e: { payload: unknown }) => void>();
/** What `retry_index` was called with, and how each call is answered by the test. */
const tries: Array<{ vaultId: string; accept: () => void; refuse: () => void }> = [];

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((command: string, args: { args: { vault_id: string } }) =>
    command !== "retry_index"
      ? new Promise(() => {})
      : new Promise<void>((resolve, reject) => {
          tries.push({ vaultId: args.args.vault_id, accept: resolve, refuse: () => reject({ kind: "vault_not_found" }) });
        }),
  ),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");
const { useVaultStore } = await import("@/stores/vault");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useHydrationStore } = await import("@/stores/hydration");

enableAutoUnmount(afterEach);

const OFF = "Search is off; your notes are not affected";
const STILL_OFF = "Search is still off; your notes are not affected";
const unavailable: IndexState = { kind: "unavailable", message: "disk full \u202Egnp", path: "/v/.serat/index.sqlite3" };
const opening: IndexState = { kind: "opening" };
const ready: IndexState = { kind: "ready", note_count: 3 };

let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;

const at = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const element = (id: string) => at(id).element as HTMLElement;
const live = () => at("index-live").text();
async function send(state: IndexState, vault = "A"): Promise<void> {
  handlers.get("index://status")!({ payload: { vault_id: vault, state } });
  await flushPromises();
}
async function openPanel(): Promise<void> {
  await at("index-off-toggle").trigger("click");
}
async function press(id: "index-strip-retry" | "index-panel-retry"): Promise<void> {
  await at(id).trigger("click");
  await flushPromises();
}
const chord = (key: string, shiftKey = false) =>
  window.dispatchEvent(new KeyboardEvent("keydown", { key, shiftKey, ctrlKey: true, bubbles: true, cancelable: true }));

beforeEach(async () => {
  handlers.clear();
  tries.length = 0;
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  await flushPromises();
  await send(unavailable);
});
afterEach(() => vi.unstubAllGlobals());

describe("the strip item and its panel", () => {
  it("takes the index state's place, says first that the notes are not affected, and announces it once", async () => {
    expect(at("index-state").exists()).toBe(false);
    expect(at("index-off-toggle").find(".index-off-words").text()).toBe(OFF);
    expect(at("index-off-toggle").find(".index-off-what").text()).toBe("What to do");
    expect(at("index-off-toggle").find(".index-off-short").text()).toBe("Search off");
    expect(at("index-strip-retry").text()).toBe("Try again");
    expect(live()).toBe(OFF);
    expect(at("index-panel").isVisible()).toBe(false); // it never opens by itself

    store.indexAnnouncement = "";
    await send(unavailable);
    expect(live()).toBe("");
  });

  it("has the ruled words in order, the message as text with its overrides shown", async () => {
    await openPanel();
    expect(at("index-off-toggle").attributes("aria-expanded")).toBe("true");
    const panel = at("index-panel");
    expect(panel.attributes("aria-labelledby")).toBe("index-panel-title");
    expect(panel.find("#index-panel-title").text()).toBe(OFF);
    const lines = panel.findAll("h2, p, button").map((e) => e.text());
    expect(lines).toEqual([
      OFF,
      "Search, backlinks and query blocks are not working, because Serat could not open or build its index, a copy it makes from your notes.",
      "Another program may be holding the index, such as a virus scanner, a backup tool or a second Serat. Close it, or check that the vault folder is there and can be written to, and that the disk has room. Then try again. If the details ask you to open the vault again, do that instead.",
      "Details: disk full \u27e8U+202E\u27e9gnp",
      "Try again",
    ]);
    expect(panel.find("bdi").exists()).toBe(true);
  });

  it("closes on Esc with focus on its button, and on a press outside", async () => {
    await openPanel();
    element("index-panel-retry").focus();
    await at("index-panel-retry").trigger("keydown", { key: "Escape" });
    expect(at("index-panel").isVisible()).toBe(false);
    expect(document.activeElement).toBe(element("index-off-toggle"));
    await openPanel();
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await flushPromises();
    expect(at("index-panel").isVisible()).toBe(false);
  });
});

describe("a try", () => {
  it("calls retry_index once with the vault id; the pressed button says so and keeps focus", async () => {
    await press("index-strip-retry");
    expect(tries.map((t) => t.vaultId)).toEqual(["A"]);
    const pressed = at("index-strip-retry");
    expect(pressed.text()).toBe("Trying again\u2026");
    expect(pressed.attributes("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(pressed.element);
    expect(live()).toBe("Trying the search index again.");

    await press("index-strip-retry");
    await openPanel();
    await press("index-panel-retry");
    expect(tries).toHaveLength(1);
  });

  it("from the panel, is said on the panel's button", async () => {
    await openPanel();
    await press("index-panel-retry");
    expect(at("index-panel-retry").text()).toBe("Trying again\u2026");
    expect(at("index-strip-retry").text()).toBe("Try again");
  });

  // Tauri orders neither the reply against the events.
  it.each(["before", "after"])("that fails, the reply %s the events: still off, announced, the panel closed", async (order) => {
    await openPanel();
    await press("index-panel-retry");
    if (order === "before") tries[0].accept();
    await send(opening);
    expect(at("index-off-toggle").exists()).toBe(false);
    expect(at("index-state").text()).toBe("Opening index\u2026");
    expect(live()).toBe("Trying the search index again."); // the plain Opening does not wipe it
    await send(unavailable);
    if (order === "after") tries[0].accept();
    await flushPromises();

    expect(at("index-off-toggle").find(".index-off-words").text()).toBe(STILL_OFF);
    expect(live()).toBe(STILL_OFF);
    expect(at("index-panel").isVisible()).toBe(false);
    expect(at("index-strip-retry").text()).toBe("Try again");
    await openPanel();
    expect(at("index-tried").text()).toBe("Tried again, and the index still could not be opened.");

    await press("index-panel-retry");
    expect(tries).toHaveLength(2);
  });

  it("that succeeds announces the Ready once and forgets the mark", async () => {
    await press("index-strip-retry");
    await send(opening);
    await send(unavailable); // a first one fails, so there is a mark to forget
    await press("index-strip-retry");
    await send(opening);
    await send(ready);
    expect(at("index-off-toggle").exists()).toBe(false);
    expect(live()).toBe("index: ready \u00b7 3 notes");
    await send(unavailable);
    expect(at("index-off-toggle").find(".index-off-words").text()).toBe(OFF);
  });

  // The try has not left `Unavailable` yet, so the same state again says nothing about how it went.
  it("is not ended by `Unavailable` sent again before `Opening`", async () => {
    await press("index-strip-retry");
    await send(unavailable);
    expect(at("index-strip-retry").text()).toBe("Trying again\u2026");
    expect(at("index-strip-retry").attributes("aria-disabled")).toBe("true");
  });

  it("that is refused leaves the live region empty, so that the next press is spoken", async () => {
    await press("index-strip-retry");
    expect(live()).toBe("Trying the search index again.");
    tries[0].refuse();
    await flushPromises();
    expect(live()).toBe("");
  });

  it("that is not accepted shows no message and offers the press again", async () => {
    await press("index-strip-retry");
    await send(opening);
    await send(unavailable);
    await press("index-strip-retry");
    const marks = store.marksText;
    tries[1].refuse();
    await flushPromises();
    expect(at("index-strip-retry").text()).toBe("Try again");
    expect(at("index-off-toggle").find(".index-off-words").text()).toBe(OFF); // the mark is dropped
    expect(store.marksText).toBe(marks);
  });

  it("under way at a vault switch is the old vault's: nothing of it reaches the new one", async () => {
    await press("index-strip-retry");
    handlers.get("vault://opened")!({ payload: { vault_id: "B", root: "/w", index: opening } });
    await flushPromises();
    expect(at("index-off-toggle").exists()).toBe(false);
    await send(unavailable, "B");
    expect(at("index-off-toggle").find(".index-off-words").text()).toBe(OFF);
    expect(at("index-strip-retry").text()).toBe("Try again");
    await press("index-strip-retry");
    expect(tries.map((t) => t.vaultId)).toEqual(["A", "B"]);
    tries[0].refuse(); // late
    await flushPromises();
    expect(at("index-strip-retry").text()).toBe("Trying again\u2026");
  });
});

// architecture.md §3.4: the editor is left alone. Nothing is closed, read again or loaded over the open note.
describe("the open note across a try", () => {
  interface Editor {
    loadNote: (text: string, path: string, hash: string) => Promise<boolean>;
    getView: () => import("@codemirror/view").EditorView;
    getText: () => string;
    isDirty: boolean; // a ref, unwrapped
    triggerSave: () => Promise<unknown>;
    undo: () => boolean;
    redo: () => boolean;
  }

  it.each(["saved", "unsaved"])("keeps its text, selection and undo history, with %s text", async (how) => {
    const editor = wrapper.getComponent(CodeMirrorEditor).vm as unknown as Editor;
    await editor.loadNote("one\ntwo\n", "a.md", "h0");
    store.setOpenBuffer("a.md", "h0");
    const view = editor.getView();
    view.dispatch({ changes: { from: 0, insert: "typed " }, userEvent: "input.type" });
    // Saved: the write answers. Unsaved: it never does (the mock's default), and the text stays unsaved all through.
    if (how === "saved") {
      vi.mocked(invoke).mockResolvedValueOnce({ hash: "h1" });
      await editor.triggerSave();
    }
    view.dispatch({ selection: { anchor: 2, head: 5 } });
    await flushPromises();
    const seen = () => ({ text: editor.getText(), selection: view.state.selection.toJSON() });
    const before = seen();
    expect(editor.isDirty).toBe(how === "unsaved");
    const calls = () => vi.mocked(invoke).mock.calls.map(([command]) => command as string);
    const asked = calls().length;

    // A try that fails, then one that succeeds.
    await press("index-strip-retry");
    await send(opening);
    await send(unavailable);
    await press("index-strip-retry");
    await send(opening);
    await send(ready);

    expect(tries).toHaveLength(2);
    expect(editor.getView()).toBe(view);
    expect(seen()).toEqual(before);
    expect(editor.isDirty).toBe(how === "unsaved");
    for (const command of ["read_file", "note_opened", "note_closed"]) expect(calls().slice(asked)).not.toContain(command);
    // The history is the one from before: the same step is there to take, and to take back.
    expect(editor.undo()).toBe(true);
    expect(editor.getText()).toBe("one\ntwo\n");
    expect(editor.redo()).toBe(true);
    expect(editor.getText()).toBe(before.text);
  });
});

describe("focus when the item goes", () => {
  it.each(["index-off-toggle", "index-strip-retry", "index-panel-retry"])(
    "leaves %s for the workspace with no note open, never for <body>",
    async (id) => {
      if (id === "index-panel-retry") await openPanel();
      element(id).focus();
      await send(opening);
      await flushPromises();
      expect(document.activeElement).not.toBe(document.body);
      expect(document.activeElement?.closest("main.workspace")).not.toBeNull();
    },
  );

  it("goes to the editor when a note is open", async () => {
    store.setOpenBuffer("a.md", "h");
    element("index-strip-retry").focus();
    await send(opening);
    await flushPromises();
    expect(wrapper.get(".cm-editor-host").element).toBe(document.activeElement);
  });

  it.each(["a viewer", "the online-only pane"])("goes to %s when that is what shows, with no note", async (what) => {
    if (what === "a viewer") wrapper.findComponent(FileTree).vm.$emit("open", { path: "p.png", newTab: false, keepFocus: true });
    else useHydrationStore().offer("far.md");
    await flushPromises();
    element("index-strip-retry").focus();
    await send(opening);
    await flushPromises();
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement?.closest(".editor-column")).not.toBeNull();
  });

  it("stays where it is when it was not on the item", async () => {
    store.setOpenBuffer("a.md", "h"); // with a note open there is somewhere focus could be taken to
    chord("f", true);
    await flushPromises();
    const input = element("search-input");
    input.focus();
    await send(opening);
    await flushPromises();
    expect(document.activeElement).toBe(input);
  });
});

describe("the palette command", () => {
  const NAME = "Try the search index again";
  const row = async () => {
    chord("k");
    await flushPromises();
    return wrapper.findAll('[role="option"]').find((option) => option.text().includes(NAME))!;
  };

  it("does what the button does", async () => {
    await (await row()).trigger("click");
    await flushPromises();
    expect(tries.map((t) => t.vaultId)).toEqual(["A"]);
  });

  it.each([
    ["Search is not off", ready],
    ["The index is already being opened", opening],
    ["The index is already being opened", { kind: "rebuilding", reason: "no_index", done: 1, total: 2, walk_complete: false }],
  ] as const)("is listed as unavailable: %s", async (reason, state) => {
    await send(state);
    expect((await row()).attributes("aria-label")).toContain(`unavailable: ${reason}`);
  });
});

describe("the panes", () => {
  it.each([
    [unavailable, "Search is off. See the status bar."],
    [{ kind: "opening", reason: "index_held_by_another_process" }, "Waiting for another Serat session. See the status bar."],
    [{ kind: "opening", reason: "previous_index_still_closing" }, "Waiting for the previous session to finish. See the status bar."],
    [opening, "Building the index \u2014 search available shortly"],
  ] as const)("the search panel takes its line from the state as it is now (%o)", async (state, line) => {
    await send(ready);
    chord("f", true);
    await flushPromises();
    expect(at("search-off").exists()).toBe(false);
    await send(state);
    expect(at("search-off").text()).toBe(line);
    await send(ready);
    expect(at("search-off").exists()).toBe(false);
  });
});
