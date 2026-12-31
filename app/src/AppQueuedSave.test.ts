// Task #374 (NFR-REL-01, FR-EDT-01; ADR-0016 §2): a save queued behind a slow one is reported like any other,
// and a save of a vault that has been closed speaks for its own note alone.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const SLOW_MS = 1500;
/** What each `save_patch` in turn ends with: `null` = written. */
let ends: unknown[] = [];
/** What `write_file` is refused with: `null` = written. */
let writeEnd: unknown = null;
let writeHangs = false;
/** What each `write_file` in turn ends with, ahead of `writeEnd`. */
let writeEnds: unknown[] = [];
const sends: string[] = [];
const commands: string[] = [];
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as { path: string };
    commands.push(cmd);
    if (cmd === "note_opened" || cmd === "note_closed") return Promise.resolve();
    if (cmd === "request_external_diff") return Promise.reject({ kind: "stale_hash", path: args.path, current_hash: "x" });
    if (cmd === "read_file") return Promise.resolve({ path: args.path, text: "b\n", hash: "hb" });
    if (cmd === "write_file")
      return new Promise((resolve, reject) => {
        if (writeHangs) return;
        const end = writeEnds.length ? writeEnds.shift() : writeEnd;
        setTimeout(() => (end ? reject(end) : resolve({ path: args.path, hash: "hw", mtime_ms: 0, bytes: 0 })), SLOW_MS);
      });
    if (cmd !== "save_patch") return new Promise(() => {});
    const n = sends.push(args.path) - 1;
    return new Promise((resolve, reject) =>
      setTimeout(() => (ends[n] ? reject(ends[n]) : resolve({ path: args.path, hash: `h${n + 1}`, mtime_ms: 0, bytes: 0 })), SLOW_MS),
    );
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
const { useVaultStore } = await import("@/stores/vault");

const SAID = "Not saved. The status bar says why.";
const NOT_WRITABLE = { kind: "not_writable", path: "a.md" };
const STALE = { kind: "stale_hash", path: "a.md", current_hash: "x" };
type Editor = {
  getView(): { state: { doc: { length: number } }; dispatch(s: object): void };
  loadNote(text: string, path: string, hash: string): Promise<boolean>;
};
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;

const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const type = () => editor().getView().dispatch({ changes: { from: editor().getView().state.doc.length, insert: "k" } });
const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);
/** Every listener, as the backend's event reaches them all. */
const emit = (name: string, payload: unknown) => handlers.get(name)!.forEach((h) => h({ payload }));
const failure = () => {
  const lines = wrapper.find('[data-testid="save-failure-lines"]');
  return lines.exists() ? lines.text() : "";
};
const said = (id = "save-failure-live") => wrapper.find(`[data-testid="${id}"]`).text();
const dirty = () => wrapper.findComponent(CodeMirrorEditor).emitted("dirty-changed")?.at(-1)?.[0];

/** A save under way, more typed, and the idle save of that queued behind it. */
async function queueBehindASlowSave(): Promise<void> {
  type();
  await wait(1100);
  type();
  await wait(1100);
  expect(sends).toHaveLength(1);
}

beforeEach(async () => {
  vi.useFakeTimers();
  ends = [];
  writeEnd = null;
  writeHangs = false;
  writeEnds = [];
  sends.length = commands.length = 0;
  handlers.clear();
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "v1", open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] } });
  store = useVaultStore(pinia);
  await flushPromises();
  await editor().loadNote("", "a.md", "h0");
});
afterEach(async () => {
  wrapper.unmount();
  await vi.runOnlyPendingTimersAsync();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a queued save", () => {
  it("that is refused is on the strip and spoken", async () => {
    ends = [null, NOT_WRITABLE];
    await queueBehindASlowSave();
    await wait(5000);
    expect(sends).toHaveLength(2);
    expect(failure()).toContain("Serat does not write this kind of file");
    expect(said()).toBe(SAID);
    expect(dirty()).toBe(true);
  });

  it("that succeeds takes the dirty dot away", async () => {
    await queueBehindASlowSave();
    await wait(5000);
    expect(sends).toHaveLength(2);
    expect(dirty()).toBe(false);
    expect(store.baseHash).toBe("h2");
  });

  it("that finds the file changed says so and asks for the difference", async () => {
    ends = [null, STALE];
    await queueBehindASlowSave();
    await wait(5000);
    expect(failure()).toContain("changed on disk");
    expect(commands).toContain("request_external_diff");
  });
});

describe("leaving a deleted note", () => {
  const open = async (path: string) => {
    wrapper.findComponent(CodeMirrorEditor).vm.$emit("open-note", path, null);
    await flushPromises();
    await wait(200);
  };
  const remove = async () => {
    emit("note://external-change", { vault_id: "v1", path: "a.md", kind: "deleted" });
    await flushPromises();
  };
  const save = () => void (editor() as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
  const text = () => (editor() as unknown as { getText(): string }).getText();
  beforeEach(() => store.setOpenBuffer("a.md", "h0"));

  it.each([
    ["has failed", 2000],
    ["is still running", 0],
  ])("is refused when its recreation %s, and goes once a recreation succeeds", async (_when, before) => {
    writeEnds = [{ kind: "io", message: "full" }];
    await remove();
    save();
    await wait(before);
    await open("c.md");
    await wait(2000);
    expect(commands).not.toContain("note_closed");
    expect(text()).toBe("");
    expect(failure()).toContain("not saved: the system would not write the file");
    expect(failure()).toContain("not opened:");
    save();
    await wait(2000);
    await open("c.md");
    expect(text()).toBe("b\n");
    expect(failure()).toBe("");
  });

  it("is free when nobody asked for it to be saved", async () => {
    await remove();
    await open("c.md");
    expect(text()).toBe("b\n");
  });

  it("forgets an earlier recreation when the note is deleted again", async () => {
    await remove();
    save();
    await wait(2000);
    await remove();
    writeEnds = [{ kind: "io", message: "full" }];
    save();
    await wait(2000);
    await open("c.md");
    expect(text()).toBe("");
  });
});

describe("a save of a vault that was closed meanwhile", () => {
  async function switchVault(): Promise<void> {
    emit("vault://opened", { vault_id: "v2", vault: "/w", name: "w" });
    await flushPromises();
    await editor().loadNote("", "b.md", "hb");
  }
  const LOST = "last changes lost: a.md was not saved before its vault closed";

  it("names the old note when it fails, and stays through the new note's saves", async () => {
    ends = [NOT_WRITABLE];
    type();
    await wait(1100);
    await switchVault();
    await wait(2000);
    expect(failure()).toBe(LOST);
    expect(said("save-lost-live")).toBe(LOST);
    expect(said()).toBe("");
    type();
    await wait(5000);
    expect(sends).toEqual(["a.md", "b.md"]);
    expect(dirty()).toBe(false);
    expect(failure()).toBe(LOST);
  });

  it("names the old note when recreating it, deleted on disk, fails", async () => {
    writeEnd = { kind: "io", message: "full" };
    emit("note://external-change", { vault_id: "v1", path: "a.md", kind: "deleted" });
    await flushPromises();
    type();
    void (editor() as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
    await switchVault();
    await wait(2000);
    expect(commands).toContain("write_file");
    expect(failure()).toBe(LOST);
  });

  async function lose(path: string): Promise<void> {
    await editor().loadNote("", path, "h0");
    ends[sends.length] = NOT_WRITABLE;
    type();
    await wait(1100);
    emit("vault://opened", { vault_id: `after-${sends.length}-${path}`, vault: "/w", name: "w" });
    await flushPromises();
    await wait(2000);
  }
  const lostLineOf = (path: string) => `last changes lost: ${path} was not saved before its vault closed`;
  const click = (id: string) => wrapper.find(`[data-testid="${id}"]`).trigger("click");

  it("speaks every new loss by name, holds each line in the panel, and drops them all on Dismiss", async () => {
    await lose("one.md");
    expect(said("save-lost-live")).toBe(lostLineOf("one.md"));
    await lose("two.md");
    expect(said("save-lost-live")).toBe(lostLineOf("two.md"));
    const button = wrapper.find('[data-testid="save-failure-toggle"]');
    expect(button.text()).toContain("Changes lost");
    expect(button.text()).toContain("and 1 more");
    await click("save-failure-toggle");
    expect(wrapper.findAll('[data-testid="save-failure-panel"] p').map((p) => p.text())).toEqual([
      lostLineOf("one.md"),
      lostLineOf("two.md"),
    ]);
    await click("save-failure-dismiss");
    expect(wrapper.find(".save-failure").exists()).toBe(false);
    expect(said("save-lost-live")).toBe("");
  });

  it("leaves focus off the body after the last Dismiss, with no note open to take it", async () => {
    document.body.appendChild(wrapper.element); // focus needs a node in the document
    await lose("one.md");
    // As Chromium does and jsdom does not: the read-only placeholder cannot take focus.
    const focus = HTMLElement.prototype.focus;
    vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (this: HTMLElement) {
      if (!this.classList.contains("cm-content")) focus.call(this);
    });
    await click("save-failure-toggle");
    (wrapper.find('[data-testid="save-failure-dismiss"]').element as HTMLElement).focus();
    await click("save-failure-dismiss");
    await flushPromises();
    expect(document.activeElement?.tagName).toBe("MAIN");
  });

  it("keeps a failure that still holds after Dismiss, which only a loss has", async () => {
    await lose("one.md");
    await editor().loadNote("", "b.md", "hb");
    ends[sends.length] = { kind: "not_writable", path: "b.md" };
    type();
    await wait(3000);
    await click("save-failure-toggle");
    expect(wrapper.findAll('[data-testid="save-failure-panel"] p')).toHaveLength(2);
    await click("save-failure-dismiss");
    expect(failure()).toContain("Serat does not write this kind of file");
    expect(failure()).not.toContain("last changes lost");
    expect(wrapper.find('[data-testid="save-failure-dismiss"]').exists()).toBe(false);
  });

  it("keeps the old note's hash from the new note when the recreation succeeds late", async () => {
    emit("note://external-change", { vault_id: "v1", path: "a.md", kind: "deleted" });
    await flushPromises();
    type();
    void (editor() as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
    await switchVault();
    const base = store.baseHash;
    await wait(2000);
    expect(commands).toContain("write_file");
    expect(store.baseHash).toBe(base);
    expect(failure()).toBe("");
  });

  it("reports text whose save had already failed, with no save running at the switch", async () => {
    ends = [NOT_WRITABLE];
    type();
    await wait(3000);
    expect(failure()).toContain("Serat does not write this kind of file");
    await switchVault();
    await flushPromises();
    expect(failure()).toBe(LOST);
    expect(said("save-lost-live")).toBe(LOST);
  });

  it("reports the closing flush's own save failing after the switch, once its last try is over", async () => {
    ends = [NOT_WRITABLE, NOT_WRITABLE];
    type();
    await wait(1100); // the idle save is under way
    emit("app://closing", { vault_id: "v1", deadline_ms: 2000 });
    await flushPromises();
    await switchVault();
    await wait(1500); // it fails; the flush tries once more
    expect(sends).toHaveLength(2);
    expect(failure()).toBe("");
    await wait(2000);
    expect(failure()).toBe(LOST);
  });

  it("says nothing when that last try writes the text", async () => {
    ends = [NOT_WRITABLE];
    type();
    await wait(1100);
    emit("app://closing", { vault_id: "v1", deadline_ms: 2000 });
    await flushPromises();
    await switchVault();
    await wait(4000);
    expect(sends).toHaveLength(2);
    expect(failure()).toBe("");
  });

  it("reports keys that no save ever took, though the one running succeeds", async () => {
    type();
    await wait(1100);
    type();
    await switchVault();
    await wait(2000);
    expect(failure()).toBe(LOST);
  });

  /** `a.md` deleted on disk, and the save command given with nothing typed since. */
  async function recreate(): Promise<void> {
    emit("note://external-change", { vault_id: "v1", path: "a.md", kind: "deleted" });
    await flushPromises();
    void (editor() as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
  }

  it.each([
    ["after", 0],
    ["before", 2000],
  ])("reports a deleted note that could not be recreated, failing %s the switch, with nothing typed", async (_when, first) => {
    writeEnd = { kind: "io", message: "full" };
    await recreate();
    await wait(first);
    await switchVault();
    await wait(2000);
    expect(failure()).toBe(LOST);
  });

  it("reports no loss when the first of two recreations wrote the note and the second was refused", async () => {
    writeEnds = [null, { kind: "io", message: "the file exists" }];
    await recreate();
    void (editor() as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
    await switchVault();
    await wait(2000);
    expect(commands.filter((c) => c === "write_file")).toHaveLength(2);
    expect(failure()).toBe("");
  });

  it("says nothing of a deleted note that was recreated, with nothing typed", async () => {
    await recreate();
    await switchVault();
    await wait(2000);
    expect(failure()).toBe("");
  });

  it("does not let one note's recreation that never ends hold back another's report", async () => {
    writeHangs = true;
    await recreate();
    await switchVault(); // a.md is now waited for, for good
    ends = [NOT_WRITABLE];
    type();
    await wait(3000);
    emit("vault://opened", { vault_id: "v3", vault: "/x", name: "x" });
    await flushPromises();
    expect(failure()).toBe("last changes lost: b.md was not saved before its vault closed");
  });

  it("speaks the same note's loss again", async () => {
    await lose("one.md");
    const region = wrapper.find('[data-testid="save-lost-live"]').element;
    const said: string[] = [];
    const observer = new MutationObserver(() => said.push(region.textContent ?? ""));
    observer.observe(region, { childList: true, characterData: true, subtree: true });
    await lose("one.md");
    observer.disconnect();
    expect(said).toContain("");
    expect(said.at(-1)).toBe(lostLineOf("one.md"));
  });

  it("says nothing of text typed and taken back before the switch", async () => {
    type();
    editor().getView().dispatch({ changes: { from: 0, to: 1 } });
    await switchVault();
    await wait(3000);
    expect(failure()).toBe("");
  });

  it("shows a path as text, with direction characters as codes", async () => {
    await lose("<img src=x>\u202Efdp.md");
    await click("save-failure-toggle");
    const item = wrapper.find(".save-failure-item");
    expect(item.find("img").exists()).toBe(false);
    expect(item.text()).toContain("<img src=x>\u27E8U+202E\u27E9fdp.md");
    expect(item.text()).not.toContain("\u202E");
  });

  it("that succeeds says nothing about the new note", async () => {
    type();
    await wait(1100);
    await switchVault();
    const base = store.baseHash;
    await wait(2000);
    expect(failure()).toBe("");
    expect(store.baseHash).toBe(base);
  });
});
