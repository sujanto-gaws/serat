// Tasks #390 and #391 in the app (NFR-REL-01, FR-EDT-01, FR-VLT-01): what a refused vault switch says (editor.md,
// "A refused vault switch") and what a reloaded page does (architecture §3.4, "After a page reload").

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Reply = (args: never) => unknown;
/** Every listener of each event: the app and the editor both take some. */
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();
/** How each command is answered; one not named is never answered. */
let replies: Record<string, Reply> = {};
const calls: Array<{ cmd: string; args: unknown }> = [];
/** Subscriptions held back, for the order at start. */
let holdListen: Promise<void> | null = null;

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
    await holdListen;
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return () => undefined;
  }),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useVaultStore } = await import("@/stores/vault");

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const READY = { kind: "ready", note_count: 1 };
const IO = { kind: "io", path: "a.md", message: "disk full" };
const written = { path: "a.md", hash: "h1", mtime_ms: 0, bytes: 0 };
const file = (text: string, hash = "h0") => ({ path: "a.md", text, hash, mtime_ms: 0 });
const status = (vault_id: string, root?: string) => ({ vault_id, root, state: READY, since_process_start_ms: 1 });
const B = { root: "/b", vault_id: "B", index: READY };

type Editor = {
  getText(): string;
  getView(): { state: { doc: { length: number }; readOnly: boolean }; dispatch(spec: unknown): void; hasFocus: boolean };
};
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;
const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const at = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args as Record<string, unknown>);
const root = () => wrapper.find(".titlebar .vault").text();
const idle = async (ms = 1000) => {
  await vi.advanceTimersByTimeAsync(ms);
  await flushPromises();
};

async function emit(name: string, payload: unknown): Promise<void> {
  for (const handler of handlers.get(name)!) handler({ payload });
  await idle(0);
}
const closing = (attempt = 1) => emit("app://closing", { vault_id: "A", deadline_ms: 2000, attempt });
const cancelled = (attempt = 1) => emit("app://closing-cancelled", { vault_id: "A", attempt });

async function start(open: string | null = "a.md"): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/a", vault_id: "A", open, exit_after_ready: false } as never;
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  await idle(0);
}
async function type(insert: string): Promise<void> {
  const view = editor().getView();
  view.dispatch({ changes: { from: view.state.doc.length, insert }, userEvent: "input.type" });
  await idle(0);
}
async function switchVault(): Promise<void> {
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
  await idle(0);
  await wrapper.get('[data-testid="command-palette"] input').setValue("Open vault");
  await wrapper.get('[data-testid="command-palette"] input').trigger("keydown", { key: "Enter" });
  await idle(0);
}

beforeEach(() => {
  vi.useFakeTimers();
  handlers.clear();
  calls.length = 0;
  holdListen = null;
  replies = {
    read_file: () => Promise.resolve(file("one")),
    note_opened: () => Promise.resolve(),
    note_closed: () => Promise.resolve(),
    save_patch: () => Promise.resolve(written),
    flush_ack: () => Promise.resolve(),
  };
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(async () => {
  // Unmounting saves once more, and a save that fails is tried again after it: answered, so that no timer of this
  // test's is left to save in the next.
  replies.save_patch = () => Promise.resolve(written);
  wrapper.unmount();
  await idle(5000); // while the timers are still fake
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const LINE = "vault not switched: a.md is not saved";
const COULD_NOT =
  "Serat could not save it. Fix the cause and save, or undo what you typed since it stopped saving, then open the vault again. If neither works, copy the text before closing Serat: closing discards it.";
const WAIT = "It is not saved yet. Wait a moment, then open the vault again.";
const panel = () => at("save-failure-panel");
const said = () => at("switch-status").text();
const lines = () => (at("save-failure-lines").exists() ? at("save-failure-lines").element.textContent! : "");

describe("a switch refused before the dialog", () => {
  beforeEach(async () => {
    replies.save_patch = () => Promise.reject(IO);
    await start();
    await type("!");
  });

  it("opens no dialog, and says so in a panel that holds the focus", async () => {
    await switchVault();
    expect(sent("choose_vault")).toHaveLength(0);
    expect(lines().split("\n")[0]).toBe(LINE);
    expect(panel().attributes("role")).toBe("dialog");
    expect(panel().attributes("aria-modal")).toBe("false");
    expect(panel().attributes("tabindex")).toBe("-1");
    expect(at("save-failure-panel").find("#switch-refused-line").text()).toBe(LINE);
    expect(at("save-failure-panel").find("#switch-refused-guidance").text()).toBe(COULD_NOT);
    expect(document.activeElement).toBe(panel().element);
    expect(store.marksText).not.toContain("not switching");
  });

  it("Esc closes the panel back to the editor, the line stays, and a second attempt opens it again", async () => {
    await switchVault();
    await panel().trigger("keydown", { key: "Escape" });
    await idle(0);
    expect(panel().isVisible()).toBe(false);
    expect(editor().getView().hasFocus).toBe(true);
    expect(lines()).toContain(LINE);
    await switchVault();
    expect(panel().isVisible()).toBe(true);
    expect(document.activeElement).toBe(panel().element);
  });

  it("the line goes when the text is safe", async () => {
    await switchVault();
    replies.save_patch = () => Promise.resolve(written);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true }));
    editor().getView().dispatch({ changes: { from: 3, to: 4 } }); // back to what was saved
    await idle();
    expect(wrapper.text()).not.toContain("vault not switched");
  });
});

it("search is behind beside a refused switch: the note comes first, and nothing is said of the saved notes", async () => {
  await start();
  await type("!");
  await emit("note://external-change", { kind: "deleted", path: "a.md", vault_id: "A" });
  await emit("index://status", { vault_id: "A", state: READY, behind: "other" });
  await switchVault();
  expect(lines()).toBe(LINE);
  expect(at("behind-unsaved").exists()).toBe(true);
  expect(at("behind-safe").exists()).toBe(false);
  expect(wrapper.find(".index-behind-short").exists()).toBe(true);
});

describe("a switch refused after the dialog", () => {
  let pick: ReturnType<typeof deferred<unknown>>;
  let save: ReturnType<typeof deferred<unknown>>;
  beforeEach(async () => {
    pick = deferred();
    save = deferred();
    replies.choose_vault = () => pick.promise;
    replies.save_patch = () => save.promise;
    await start();
    await switchVault();
  });

  it("the save failed: the line and its guidance, never the raw error, and the editor writable again", async () => {
    await type("!");
    await closing();
    save.reject(IO);
    await idle(0);
    expect(sent("flush_ack")).toEqual([{ vault_id: "A", attempt: 1, saved: false }]);
    await cancelled();
    pick.reject({ kind: "vault_not_closed" });
    await idle(0);
    expect(lines()).toContain(LINE);
    expect(panel().text()).toContain(COULD_NOT);
    expect(wrapper.text()).not.toContain("vault_not_closed");
    expect(editor().getView().state.readOnly).toBe(false);
  });

  it("the answer alone does not make the editor writable", async () => {
    await closing();
    pick.reject({ kind: "vault_not_closed" });
    await idle(0);
    expect(editor().getView().state.readOnly).toBe(true);
    await cancelled();
    expect(editor().getView().state.readOnly).toBe(false);
  });

  it("says it is saving only when the wait passes 500 ms, and takes it down on the answer", async () => {
    await type("!");
    await closing();
    await idle(499);
    expect(said()).toBe("");
    await idle(1);
    expect(said()).toBe("Saving before switching vaults\u2026");
    expect(at("switch-status").attributes("role")).toBe("status");
    pick.reject({ kind: "vault_not_closed" });
    await idle(0);
    expect(said()).toBe("");
    expect(panel().text()).toContain(WAIT);
  });

  it("a slow save that has landed by the refusal: no line, and the strip says to try again", async () => {
    await type("!");
    await closing();
    save.resolve(written);
    await idle(0);
    await cancelled();
    pick.reject({ kind: "vault_not_closed" });
    await idle(0);
    expect(said()).toBe("vault not switched: saving took too long. It is saved now, so try again.");
    expect(wrapper.text()).not.toContain("is not saved");
  });

  it("a switch that goes through takes a refusal's line away", async () => {
    await type("!");
    await closing();
    save.reject(IO);
    await idle(0);
    await cancelled();
    pick.reject({ kind: "vault_not_closed" });
    await idle(0);
    expect(lines()).toContain(LINE);
    replies.save_patch = () => Promise.resolve(written);
    await closing(2);
    await emit("vault://opened", B);
    expect(wrapper.text()).not.toContain("vault not switched");
    expect(panel().exists()).toBe(false);
  });

  it("*Try again* pressed during the wait shows that it was pressed", async () => {
    await emit("index://status", { vault_id: "A", state: { kind: "unavailable", message: "m", path: "/a/i" } });
    await type("!");
    await closing();
    await at("index-strip-retry").trigger("click");
    await idle(0);
    expect(at("index-strip-retry").text()).toContain("Trying again");
  });
});

it("a closing window says nothing of a switch", async () => {
  replies.save_patch = () => new Promise(() => {});
  await start();
  await type("!");
  await closing();
  await idle(600);
  expect(at("switch-status").text()).toBe("");
});

// Update 7 of the brief (from the #374 review): a save has failed and its line shows, the retry never returns,
// and the user switches vault.
it("a failed save whose retry never returns: the switch waits, and the note's line stays", async () => {
  let hang = false;
  const hanging: Array<ReturnType<typeof deferred<unknown>>> = [];
  replies.save_patch = () => {
    if (!hang) return Promise.reject(IO);
    hanging.push(deferred<unknown>());
    return hanging.at(-1)!.promise;
  };
  replies.choose_vault = () => Promise.resolve(B);
  await start();
  await type("!");
  await idle();
  expect(lines()).toContain("not saved:");
  hang = true;
  await type("?");
  await idle();
  expect(hanging).toHaveLength(1); // the retry, which never returns
  await switchVault();
  await idle(2000); // #441: waited for, and said at 2 s
  expect(sent("choose_vault")).toHaveLength(0);
  expect(lines()).toContain("vault not switched yet: still saving a.md");
  expect(lines()).toContain("not saved:");
  expect(root()).toBe("/a");
  expect(editor().getText()).toBe("one!?");
  expect(hanging).toHaveLength(1);
  replies.save_patch = () => Promise.resolve(written);
  hanging[0]!.resolve(written); // answered before the unmount, which would save once more
  await idle();
});

describe("after a page reload", () => {
  const answerStatus = (answer: unknown) => (replies.index_status = () => Promise.resolve(answer));

  it("(1) another vault is open: its root, its tree and its events, and the launch note is dropped", async () => {
    answerStatus(status("B", "/b"));
    await start();
    expect(root()).toBe("/b");
    expect(store.vaultId).toBe("B");
    expect(editor().getText()).toBe("");
    expect(sent("open_tree")).toHaveLength(2);
    await emit("index://status", { vault_id: "B", state: { kind: "ready", note_count: 7 } });
    expect(store.marksText + wrapper.text()).toContain("7");
    await emit("app://closing", { vault_id: "B", deadline_ms: 2000, attempt: 1 });
    expect(sent("flush_ack")).toEqual([{ vault_id: "B", attempt: 1, saved: true }]);
  });

  it("(2) no vault is open: the page shows that, not the launch vault", async () => {
    answerStatus(status(""));
    await start();
    expect(at("no-vault-open").exists()).toBe(true);
    expect(root()).toBe("no vault");
  });

  it.each(["after the empty answer", "while the question is open", "after a second empty answer"])(
    "(3) an index://status of another vault %s: asked again, and adopted",
    async (when) => {
      const first = deferred<unknown>();
      let asked = 0;
      replies.index_status = () => {
        asked += 1;
        if (asked === 1) return when === "while the question is open" ? first.promise : Promise.resolve(status(""));
        if (asked === 2 && when === "after a second empty answer") return Promise.resolve(status(""));
        return Promise.resolve(status("B", "/b"));
      };
      await start();
      const event = { vault_id: "B", state: { kind: "opening" } };
      await emit("index://status", event);
      if (when === "while the question is open") first.resolve(status(""));
      if (when === "after a second empty answer") await emit("index://status", event);
      await idle(0);
      expect(root()).toBe("/b");
    },
  );

  it("(4) vault://opened, then a late answer with the old vault: the new one stays", async () => {
    const answer = deferred<unknown>();
    replies.index_status = () => answer.promise;
    await start();
    await emit("vault://opened", B);
    answer.resolve(status("A", "/a"));
    await idle(0);
    expect(root()).toBe("/b");
    expect(store.vaultId).toBe("B");
  });

  const unload = () => {
    const event = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(event);
    return event.defaultPrevented;
  };

  it("(5) beforeunload asks while text is unsaved, and not from app://closing until a cancel", async () => {
    const save = deferred<unknown>();
    replies.save_patch = () => save.promise;
    await start();
    expect(unload()).toBe(false);
    await type("!");
    expect(unload()).toBe(true);
    await idle(0);
    expect(sent("save_patch")).toHaveLength(1); // and the save is started
    await closing();
    expect(unload()).toBe(false);
    await cancelled();
    expect(unload()).toBe(true);
    expect(sent("save_patch")).toHaveLength(1);
    save.resolve(written);
    await idle();
  });

  it("(6) F5 and Ctrl R are swallowed, Shift too, and nothing near them", async () => {
    await start();
    const swallowed = (init: KeyboardEventInit) => {
      const event = new KeyboardEvent("keydown", { ...init, bubbles: true, cancelable: true });
      editor().getView(); // the listener is on the window, ahead of the editor
      window.dispatchEvent(event);
      return event.defaultPrevented;
    };
    expect([{ key: "F5" }, { key: "F5", shiftKey: true }, { key: "r", ctrlKey: true }, { key: "R", ctrlKey: true, shiftKey: true }].map(swallowed)).toEqual([true, true, true, true]);
    expect([{ key: "r" }, { key: "F6" }].map(swallowed)).toEqual([false, false]);
  });

  it("(7) text typed into the launch note is saved before the note is dropped", async () => {
    const answer = deferred<unknown>();
    replies.index_status = () => answer.promise;
    await start();
    await type("!");
    answer.resolve(status("B", "/b"));
    await idle(0);
    expect(sent("save_patch")).toContainEqual(expect.objectContaining({ path: "a.md", base_hash: "h0" }));
    expect(editor().getText()).toBe("");
    expect(root()).toBe("/b");
  });

  it("(7) a save that fails keeps the note and its text, and a closing of the new vault is answered for it", async () => {
    const answer = deferred<unknown>();
    replies.index_status = () => answer.promise;
    replies.save_patch = () => Promise.reject(IO);
    await start();
    await type("!");
    answer.resolve(status("B", "/b"));
    await idle(0);
    expect(editor().getText()).toBe("one!");
    expect(root()).toBe("/b");
    expect(wrapper.text()).toContain("not opened");
    await emit("app://closing", { vault_id: "B", deadline_ms: 2000, attempt: 1 });
    expect(sent("flush_ack")).toEqual([{ vault_id: "B", attempt: 1, saved: false }]);
  });

  it("(8) the question waits for both subscriptions", async () => {
    const listening = deferred<void>();
    holdListen = listening.promise;
    await start();
    await idle(0);
    expect(sent("index_status")).toHaveLength(0);
    listening.resolve();
    await idle(0);
    expect(sent("index_status")).toHaveLength(1);
  });
});

it("(9 of the first half) a note reopened while the registration brings newer text: the older read is not installed", async () => {
  const registered = deferred<void>();
  const reread = deferred<unknown>();
  let reads = 0;
  replies.read_file = () => {
    reads += 1;
    if (reads === 1) return Promise.resolve(file("one"));
    if (reads === 2) return reread.promise; // the reopen's own read
    return Promise.resolve(file("newer", "h9")); // the registration's
  };
  let opens = 0;
  replies.note_opened = () => (++opens === 1 ? registered.promise : Promise.resolve());
  await start();
  wrapper.findComponent(FileTree).vm.$emit("open", { path: "a.md", newTab: false, keepFocus: false });
  await idle(0);
  registered.reject({ kind: "stale_hash", path: "a.md", current_hash: "h9" });
  await idle(0);
  expect(editor().getText()).toBe("newer");
  reread.resolve(file("one"));
  await idle(0);
  expect(editor().getText()).toBe("newer");
});

// Task #392 (FR-EDT-01, NFR-REL-01): an older text is not installed over a newer one.
describe("an older text is not installed over a newer one", () => {
  const openFromTree = async (path = "a.md") => {
    wrapper.findComponent(FileTree).vm.$emit("open", { path, newTab: false, keepFocus: false });
    await idle(0);
  };
  const undoTyped = async () => {
    const content = wrapper.find(".cm-editor-host").element.shadowRoot!.querySelector(".cm-content")!;
    content.dispatchEvent(new KeyboardEvent("keydown", { key: "z", ctrlKey: true, bubbles: true, cancelable: true }));
    await idle(0);
  };
  /** The launch read held back, the note (or another) opened from the tree and typed in meanwhile. */
  async function lateLaunchRead(path: string, saved: boolean): Promise<void> {
    const launch = deferred<unknown>();
    let reads = 0;
    replies.read_file = (args: never) => {
      const asked = (args as { path: string }).path;
      return ++reads === 1 ? launch.promise : Promise.resolve({ ...file("one"), path: asked });
    };
    if (!saved) replies.save_patch = () => new Promise(() => {});
    await start();
    await openFromTree(path);
    await type("!");
    await idle(saved ? 1000 : 0);
    launch.resolve(file("one"));
    await idle(0);
    expect(editor().getText()).toBe("one!");
    expect(store.openNote).toBe(path);
    await undoTyped();
    expect(editor().getText()).toBe("one");
  }

  it.each([
    ["saved by then", true],
    ["not saved by then", false],
  ])("(1) the launch read returns after the same note was opened and typed in, %s", (_, saved) => lateLaunchRead("a.md", saved));

  it.each([
    ["saved by then", true],
    ["not saved by then", false],
  ])("(2) the same with another note, %s", (_, saved) => lateLaunchRead("b.md", saved));

  it("(3) a removed note is back and a key is typed during the save: the key stays, and saves", async () => {
    const save = deferred<unknown>();
    let saves = 0;
    replies.save_patch = () => (++saves === 1 ? save.promise : Promise.resolve({ ...written, hash: `h${saves}` }));
    // The read after the save is held back, so that what is seen is what the load itself left.
    let reads = 0;
    replies.read_file = () => (++reads < 3 ? Promise.resolve(file("one")) : new Promise(() => {}));
    await start();
    await type("!");
    await emit("note://external-change", { kind: "deleted", path: "a.md", vault_id: "A" });
    await openFromTree();
    await type("?");
    save.resolve(written);
    await idle();
    expect(editor().getText()).toBe("one!?");
    await type("#");
    await idle();
    expect(sent("save_patch").map((a) => a.base_hash)).toEqual(["h0", "h1", "h2"]);
    expect(at("keep-mine").exists()).toBe(false);
  });

  it("(4) nothing unsaved and newer text on disk: installed, as before", async () => {
    let reads = 0;
    replies.read_file = () => Promise.resolve(++reads === 1 ? file("one") : file("newer", "h9"));
    await start();
    await openFromTree();
    expect(editor().getText()).toBe("newer");
  });
});

// Review of #390 (S4b, f, g): each test fails without the line it names.
describe("what an adopted vault is", () => {
  it("vault://opened of the vault that is open leaves its note and the unsaved text (S4b)", async () => {
    replies.save_patch = () => Promise.reject(IO);
    await start();
    await type("!");
    await emit("vault://opened", { root: "/a", vault_id: "A", index: READY });
    expect(editor().getText()).toBe("one!");
    expect(sent("note_closed")).toHaveLength(0);
  });

  it("a switch made with no note open: the next note is writable (S4f)", async () => {
    await start(null);
    await closing();
    await emit("vault://opened", B);
    wrapper.findComponent(FileTree).vm.$emit("open", { path: "a.md", newTab: false, keepFocus: false });
    await idle(0);
    expect(editor().getText()).toBe("one");
    expect(editor().getView().state.readOnly).toBe(false);
  });

  it("an index_status answer that says no vault, after vault://opened, changes nothing (S4g)", async () => {
    const answer = deferred<unknown>();
    replies.index_status = () => answer.promise;
    await start();
    await emit("vault://opened", B);
    answer.resolve(status(""));
    await idle(0);
    expect(root()).toBe("/b");
    expect(store.vaultId).toBe("B");
  });

  it("vault://opened while a reload's save is running wins over what index_status said (S4g)", async () => {
    const answer = deferred<unknown>();
    const save = deferred<unknown>();
    replies.index_status = () => answer.promise;
    replies.save_patch = () => save.promise;
    await start();
    await type("!");
    answer.resolve(status("C", "/c"));
    await idle(0);
    await emit("vault://opened", B);
    save.resolve(written);
    await idle(0);
    expect(root()).toBe("/b");
    expect(store.vaultId).toBe("B");
  });
});
