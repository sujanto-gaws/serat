// Task #374 (FR-EDT-01, NFR-REL-01; ADR-0016 §4): the states of a note deleted on disk. Whatever the file
// does and however a recreation ends, there is a way out of the note, and nothing typed goes without a word.
//
//   file \ recreation   none            running                failed (I/O)          refused            written
//   absent              free if clean   waits, then decides    kept; save retries    kept; save again   ordinary note
//   back, unchanged     free, or the    refused as existing:   save, reopen or a     as failed          ordinary note
//                       save command    matched                saved edit lifts it
//   back, changed       finds it back   refused, then merged   save, reopen or a     as failed          ordinary note
//                                       or put to the user     change event lifts
//
// "Kept" refuses to leave, as for any unsaved text. A vault switch reports what is on no disk.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Patch } from "@/ipc/generated/Patch";

const OLD = "old\n";
const OTHER = "someone else\n";
const WRITE_MS = 1500;
const hashOf = (text: string) => `h:${text}`;

/** `a.md` on disk; `null` = deleted. */
let disk: string | null = OLD;
/** The bases serat-app holds the bytes of. */
const bases = new Map<string, string>();
/** What each `write_file` in turn is refused with, whatever the disk says. */
let writeFailures: unknown[] = [];
/** How long each `save_patch` in turn takes to answer, and what it is refused with. */
let saveDelays: number[] = [];
let saveFailures: unknown[] = [];
/** The file is removed again as soon as a `write_file` has written it. */
let removedAfterWrite = false;
const commands: string[] = [];
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();

const offsetOf = (text: string, at: { line: number; col: number }) =>
  text.split("\n").slice(0, at.line).reduce((n, line) => n + line.length + 1, 0) + at.col;
const endOf = (text: string) => {
  const lines = text.split("\n");
  return { line: lines.length - 1, col: lines[lines.length - 1].length };
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as { path: string; base_hash: string; text: string; patches: Patch[] };
    const path = args.path;
    commands.push(cmd);
    const stale = () => Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(disk ?? "") });
    const written = (text: string) => {
      disk = text;
      bases.set(hashOf(text), text);
      return { path, hash: hashOf(text), mtime_ms: 0, bytes: 0 };
    };
    switch (cmd) {
      case "read_file":
        if (path !== "a.md") return Promise.resolve({ path, text: "c\n", hash: "hc" });
        if (disk === null) return Promise.reject({ kind: "not_found", path });
        bases.set(hashOf(disk), disk);
        return Promise.resolve({ path, text: disk, hash: hashOf(disk) });
      case "save_patch": {
        const delay = saveDelays.shift() ?? 0;
        const refusal = saveFailures.shift();
        const after = <T>(answer: T) => (delay ? new Promise<T>((r) => setTimeout(() => r(answer), delay)) : Promise.resolve(answer));
        if (refusal) return after(null).then(() => Promise.reject(refusal));
        if (disk === null) return Promise.reject({ kind: "not_found", path });
        if (args.base_hash !== hashOf(disk)) return stale();
        let text: string = disk;
        for (const p of [...args.patches].reverse()) text = text.slice(0, offsetOf(disk, p.from)) + p.insert + text.slice(offsetOf(disk, p.to));
        return after(written(text));
      }
      case "write_file": {
        const failure = writeFailures.shift();
        return new Promise((resolve, reject) =>
          setTimeout(() => {
            if (failure) reject(failure);
            else if (disk !== null) void stale().catch(reject);
            else {
              resolve(written(args.text));
              if (removedAfterWrite) disk = null;
              removedAfterWrite = false;
            }
          }, WRITE_MS),
        );
      }
      case "request_external_diff": {
        if (disk === null) return Promise.resolve({ kind: "deleted", vault_id: "v1", path });
        if (args.base_hash === hashOf(disk)) return Promise.resolve(null);
        const base = bases.get(args.base_hash);
        if (base === undefined) return stale();
        const edits = [{ from: { line: 0, col: 0 }, to: endOf(base), insert: disk }];
        return Promise.resolve({ kind: "changed", vault_id: "v1", path, base_hash: args.base_hash, new_hash: hashOf(disk), edits, whole: true });
      }
      case "note_opened":
      case "note_closed":
      case "flush_ack":
        return Promise.resolve();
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
const { useVaultStore } = await import("@/stores/vault");

type Editor = {
  getText(): string;
  getView(): { state: { doc: { length: number } }; dispatch(s: object): void };
  loadNote(text: string, path: string, hash: string): Promise<boolean>;
  triggerSave(): Promise<unknown>;
};
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;

const component = () => wrapper.findComponent(CodeMirrorEditor);
const editor = () => component().vm as unknown as Editor;
const emit = (name: string, payload: unknown) => handlers.get(name)!.forEach((h) => h({ payload }));
const wait = async (ms: number) => {
  await vi.advanceTimersByTimeAsync(ms);
  await flushPromises();
};
/** How often the user's typing reached the editor: a read-only one takes none. */
let typedCount = 0;
const type = (text: string) => {
  editor().getView().dispatch({ changes: { from: editor().getView().state.doc.length, insert: text } });
  typedCount += 1;
};
const save = () => void editor().triggerSave();
const open = async (path: string) => {
  component().vm.$emit("open-note", path, null);
  await wait(10);
};
const external = async (change: Record<string, unknown>) => {
  emit("note://external-change", { vault_id: "v1", path: "a.md", ...change });
  await wait(0);
};
const failure = () => {
  const lines = wrapper.find('[data-testid="save-failure-lines"]');
  return lines.exists() ? lines.text() : "";
};
const onA = () => editor().getText() !== "c\n" && editor().getText() !== "";
const LOST = "last changes lost: a.md was not saved before its vault closed";

beforeEach(async () => {
  vi.useFakeTimers();
  disk = OLD;
  bases.clear();
  bases.set(hashOf(OLD), OLD);
  writeFailures = [];
  saveDelays = [];
  saveFailures = [];
  removedAfterWrite = false;
  typedCount = 0;
  commands.length = 0;
  handlers.clear();
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "v1", open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  await flushPromises();
  await editor().loadNote(OLD, "a.md", hashOf(OLD));
  store.setOpenBuffer("a.md", hashOf(OLD));
});
afterEach(async () => {
  wrapper.unmount();
  // Everything this App still has under way ends here, with no file left for it to write into the next case.
  disk = null;
  await vi.advanceTimersByTimeAsync(20_000);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function remove(): Promise<void> {
  disk = null;
  await external({ kind: "deleted" });
}

const IO = { kind: "io", path: "a.md", message: "busy" };
const RECREATIONS = {
  none: async () => undefined,
  running: async () => save(),
  failed: async () => {
    writeFailures = [IO];
    save();
    await wait(WRITE_MS);
  },
  refused: async () => {
    writeFailures = [{ kind: "not_writable", path: "a.md" }];
    save();
    await wait(WRITE_MS);
  },
  written: async () => {
    save();
    await wait(WRITE_MS);
  },
};
const FILES = {
  absent: () => undefined,
  "back unchanged": () => void (disk = OLD),
  "back changed": () => void (disk = OTHER),
};
const ACTIONS = {
  "open another": async () => {
    await open("c.md");
    await wait(WRITE_MS * 2);
  },
  "open another, typing meanwhile": async () => {
    await open("c.md");
    if (onA()) type("kk");
    await wait(WRITE_MS * 4);
  },
  "open the same": async () => {
    await open("a.md");
    await wait(WRITE_MS * 2);
  },
  "switch vaults": async () => {
    emit("vault://opened", { vault_id: "v2", vault: "/w", name: "w" });
    await wait(WRITE_MS * 3);
  },
  "close the window": async () => {
    emit("app://closing", { vault_id: "v1", deadline_ms: 2000 });
    await wait(10);
    emit("vault://opened", { vault_id: "v2", vault: "/w", name: "w" });
    await wait(WRITE_MS * 3);
  },
  type: async () => {
    type("kk");
    await wait(WRITE_MS * 3);
  },
};

const CELLS = Object.keys(RECREATIONS).flatMap((recreation) =>
  Object.keys(FILES).flatMap((file) =>
    Object.keys(ACTIONS).map((action) => [file, recreation, action] as [keyof typeof FILES, keyof typeof RECREATIONS, keyof typeof ACTIONS]),
  ),
);

describe("a deleted note, state by state", () => {
  it.each(CELLS)("file %s, recreation %s, then %s: nothing lost in silence, and a way out", async (file, recreation, action) => {
    await remove();
    await RECREATIONS[recreation]();
    // A written note is on disk already: what "the file" does next happens to it.
    const again = file === "absent" && recreation === "written";
    if (again) await remove(); // a second deletion, of which nothing has been asked
    FILES[file]();
    const asked = recreation !== "none" && !again;
    await ACTIONS[action]();
    const typed = typedCount > 0;
    const switched = action === "switch vaults" || action === "close the window";

    // Nothing lost in silence: what was typed, and a note asked to be saved and on no disk.
    const kept = !switched && onA();
    const reported = failure().includes(LOST);
    if (typed) expect(disk?.includes("kk") || (kept && editor().getText().includes("kk")) || reported).toBe(true);
    if (asked && disk === null) expect(kept || reported).toBe(true);
    // No false alarm: a report is of a save asked for and not made, or of typing that is on no disk. A vault
    // switch with the file back and nothing said of it is one: the text asked to be saved was not written.
    if (reported) expect((asked && recreation !== "written") || disk === null || (typed && !disk.includes("kk"))).toBe(true);

    // A way out: with the disk taking writes again, the save command then leaving works, or the conflict is put to the user.
    if (switched || !onA()) return;
    writeFailures = [];
    save();
    await wait(WRITE_MS * 3);
    await open("c.md");
    await wait(WRITE_MS * 3);
    const conflict = wrapper.find('[data-testid="external-conflict"]').exists();
    expect(editor().getText() === "c\n" || conflict).toBe(true);
  });
});

describe("a deleted note whose file is back", () => {
  it.each([
    ["unchanged", OLD],
    ["changed", OTHER],
  ])("%s: a recreation refused because of it lifts the deletion and shows the file", async (_name, back) => {
    await remove();
    disk = back;
    save();
    await wait(WRITE_MS);
    expect(commands).toContain("request_external_diff");
    expect(editor().getText()).toBe(back);
    expect(failure()).toBe("");
    await open("c.md");
    expect(editor().getText()).toBe("c\n");
  });

  const changed = () => {
    const edits = [{ from: { line: 0, col: 0 }, to: endOf(OLD), insert: OTHER }];
    return external({ kind: "changed", base_hash: hashOf(OLD), new_hash: hashOf(OTHER), edits, whole: true });
  };

  it.each([
    ["the save command", OLD, async () => save()],
    ["reopening it", OLD, async () => open("a.md")],
    ["a change event", OTHER, changed],
  ])("after a recreation that failed, is freed by %s", async (_name, back, act) => {
    await remove();
    writeFailures = [IO];
    save();
    await wait(WRITE_MS);
    disk = back;
    await open("c.md");
    expect(editor().getText()).toBe(OLD); // still kept: nothing has said the file is back
    await act();
    await wait(WRITE_MS * 2);
    await open("c.md");
    await wait(10);
    expect(editor().getText()).toBe("c\n");
  });

  it("keeps what was typed while an open waited for the recreation, and saves it first", async () => {
    await remove();
    save();
    await open("c.md");
    type("kk");
    await wait(WRITE_MS * 3);
    expect(disk).toBe(`${OLD}kk`);
    expect(editor().getText()).toBe("c\n");
  });

  it("says nothing was lost when the vault is switched after the refusal", async () => {
    await remove();
    disk = OLD;
    save();
    await wait(WRITE_MS);
    emit("vault://opened", { vault_id: "v2", vault: "/w", name: "w" });
    await wait(WRITE_MS);
    expect(failure()).not.toContain(LOST);
  });

  it("puts unsaved text against a changed file to the user when the note is opened again", async () => {
    await remove();
    type("kk");
    disk = OTHER;
    await open("a.md");
    await wait(WRITE_MS);
    expect(wrapper.find('[data-testid="external-conflict"]').exists()).toBe(true);
    expect(editor().getText()).toBe(`${OLD}kk`);
    expect(disk).toBe(OTHER);
  });

  it("keeps what was typed and saved while the same note was being opened again", async () => {
    await remove();
    disk = OLD;
    save();
    await open("a.md");
    type("kk");
    await wait(WRITE_MS * 3);
    expect(disk).toBe(`${OLD}kk`);
    expect(editor().getText()).toBe(`${OLD}kk`);
    expect(store.baseHash).toBe(hashOf(`${OLD}kk`));
    type("m");
    await wait(WRITE_MS * 3);
    expect(wrapper.find('[data-testid="external-conflict"]').exists()).toBe(false);
    expect(disk).toBe(`${OLD}kkm`);
  });

  it("is an ordinary note once a save of it has gone through, and can be left", async () => {
    await remove();
    writeFailures = [IO];
    save();
    await wait(WRITE_MS);
    disk = OLD;
    type("kk");
    await open("c.md");
    await wait(WRITE_MS);
    expect(disk).toBe(`${OLD}kk`);
    expect(editor().getText()).toBe("c\n");
    expect(failure()).toBe("");
    expect(wrapper.find('[data-testid="serat-editor"]').text()).not.toContain("deleted on disk");
  });

  /** A recreation that failed, the file back, and unsaved text on its way there as another note is opened. */
  async function leaveWithASlowSave(): Promise<void> {
    await remove();
    writeFailures = [IO];
    save();
    await wait(WRITE_MS);
    disk = OLD;
    type("kk");
    saveDelays = [WRITE_MS];
    await open("c.md");
  }

  it("but not when reported deleted again during the save: the note stays, with its text", async () => {
    await leaveWithASlowSave();
    await remove();
    await wait(WRITE_MS * 2);
    expect(editor().getText()).toBe(`${OLD}kk`);
    expect(wrapper.find('[data-testid="serat-editor"]').text()).toContain("deleted on disk");
    await open("c.md");
    await wait(WRITE_MS);
    expect(editor().getText()).toBe(`${OLD}kk`);
  });

  it("nor by the recreation's own write, when reported deleted again while it ran", async () => {
    type("aa");
    await remove();
    removedAfterWrite = true;
    save();
    await wait(100);
    await external({ kind: "deleted" });
    type("kk");
    await open("c.md");
    await wait(WRITE_MS * 2);
    expect(editor().getText()).toBe(`${OLD}aakk`);
    expect(wrapper.find('[data-testid="serat-editor"]').text()).toContain("deleted on disk");
    save();
    await wait(WRITE_MS * 2);
    expect(disk).toBe(`${OLD}aakk`);
    await open("c.md");
    await wait(WRITE_MS);
    expect(editor().getText()).toBe("c\n");
  });

  it("also when a later save fails", async () => {
    saveFailures = [undefined, IO];
    await leaveWithASlowSave();
    type("m");
    await wait(WRITE_MS + 100);
    expect(editor().getText()).toBe(`${OLD}kkm`);
    expect(disk).toBe(`${OLD}kk`);
    expect(wrapper.find('[data-testid="serat-editor"]').text()).not.toContain("deleted on disk");
  });

  it("stays deleted when it is reported gone again during the write, and a save then finds it", async () => {
    await remove();
    save();
    await wait(100);
    await external({ kind: "deleted" });
    await wait(WRITE_MS);
    expect(wrapper.find('[data-testid="external-notice"]').text()).toContain("deleted on disk");
    save();
    await wait(WRITE_MS);
    expect(wrapper.find('[data-testid="serat-editor"]').text()).not.toContain("deleted on disk");
    expect(failure()).toBe("");
  });

  it("says nothing of a second save command that the first one's file refuses", async () => {
    await remove();
    save();
    await wait(100);
    save();
    await wait(WRITE_MS * 2);
    expect(commands.filter((c) => c === "write_file")).toHaveLength(2);
    expect(failure()).toBe("");
    await open("c.md");
    expect(failure()).toBe("");
  });
});
