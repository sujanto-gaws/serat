// "Search is behind" (#423; index-state-copy.md), TC-231 and TC-233 to TC-238. Each case first shows the thing
// present, so that a check that something is absent cannot pass without the feature. TC-232, the widths, is in
// bench/editor-latency/tests/strip-layout.spec.ts.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { IndexStatus } from "@/ipc/generated/IndexStatus";
import type { PaneIpcAdapter } from "@/ipc/paneAdapter";

const handlers = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => new Promise(() => {})),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("@/App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: SearchPanel } = await import("@/panes/SearchPanel.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useHydrationStore } = await import("@/stores/hydration");

const MAY_MISS = "Search may miss some changes";
const IS_BEHIND = "Search is behind";
const SECOND =
  "Search, backlinks and query blocks still work, but may show a note as it was before, or leave it out. Serat could not put every change into its index, a copy it makes from your notes.";
const CAUSES = {
  locked:
    "Another program is using the index, such as a virus scanner, a backup tool or a second Serat. Close it if you can. Serat catches up by itself when the index is free.",
  disk_full: "The disk is full. Make room, and Serat catches up by itself.",
  read_only: "Serat cannot write to the .serat folder in your vault. Once it can be written to, Serat catches up by itself.",
  other: "This may be one note or every change. If this stays, open the vault again. If it comes back, search may go on missing that change.",
};
const SAFE = "This does not harm your notes: the index is only a copy of them.";
const SAFE_WRITING =
  "This does not harm the notes Serat has saved. Saving may fail too: if the status bar says a note is not saved, deal with that first.";
const UNSAVED = "A note is not saved. See to that first, in the status bar, and do not close Serat before it is saved.";
const IN_SEARCH = "Some changes may be missing. See the status bar.";

const READY = { kind: "ready", note_count: 12 };
let wrapper: VueWrapper;
afterEach(() => {
  wrapper.unmount();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function open(): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
}

async function status(extra: object = {}): Promise<void> {
  handlers.get("index://status")!({ payload: { vault_id: "A", state: READY, ...extra } });
  await flushPromises();
}

const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const toggle = () => find("behind-toggle");
const panel = () => find("behind-panel");
const said = () => find("behind-live").text();
const paragraphs = () => panel().findAll("p").map((p) => p.text());
const editor = () => wrapper.getComponent(CodeMirrorEditor);
const press = async (target: Element, key: string) => {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  await flushPromises();
};

describe("search is behind", () => {
  it("TC-231: the item takes the index state's place, when the status says so and not before", async () => {
    vi.useFakeTimers();
    await open();
    await status();
    expect(find("index-state").text()).toContain("index: ready");
    await status({ behind: "locked" });
    const button = toggle();
    expect(button.attributes("aria-expanded")).toBe("false");
    expect(button.get(".index-off-words").text()).toBe(IS_BEHIND);
    const description = wrapper.get(`#${button.attributes("aria-describedby")}`);
    expect(description.text()).toBe(MAY_MISS);
    expect(description.attributes("hidden")).toBeDefined();
    expect(button.attributes("title")!.split("\n")[0]).toBe(MAY_MISS);
    expect(button.get(".index-off-what").text()).toBe("What to do");
    expect(find("index-state").exists()).toBe(false);
    expect(find("index-strip-retry").exists()).toBe(false);
    expect(button.text()).not.toMatch(/saved/);
    expect(panel().isVisible()).toBe(false);
    await status();
    expect(toggle().exists()).toBe(false);
    expect(find("index-state").text()).toContain("index: ready");
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(toggle().exists()).toBe(false);
  });

  it.each([
    ["locked", CAUSES.locked, SAFE],
    ["disk_full", CAUSES.disk_full, SAFE_WRITING],
    ["read_only", CAUSES.read_only, SAFE_WRITING],
    ["other", CAUSES.other, SAFE],
    ["something_new", CAUSES.other, SAFE],
  ])("TC-233: the panel for %s", async (cause, words, notes) => {
    await open();
    await status({ behind: cause });
    await toggle().trigger("click");
    expect(panel().isVisible()).toBe(true);
    expect(panel().attributes("aria-labelledby")).toBe("behind-panel-title");
    expect(panel().get("#behind-panel-title").text()).toBe(MAY_MISS);
    expect(paragraphs()).toEqual([SECOND, words, notes]);
  });

  it("TC-233: a new cause changes the open panel", async () => {
    await open();
    await status({ behind: "locked" });
    await toggle().trigger("click");
    expect(paragraphs()).toEqual([SECOND, CAUSES.locked, SAFE]);
    await status({ behind: "disk_full" });
    expect(panel().isVisible()).toBe(true);
    expect(paragraphs()).toEqual([SECOND, CAUSES.disk_full, SAFE_WRITING]);
  });

  const io = { kind: "rejected", error: { kind: "io", message: "busy" } };
  const written = { kind: "saved", written: { path: "a.md", hash: "h1", mtime_ms: 0, bytes: 12 } };
  const lines: [string, () => void, () => void][] = [
    ["a failed save", () => editor().vm.$emit("save-outcome", io as never), () => editor().vm.$emit("save-outcome", written as never)],
    ["a file changed on disk", () => editor().vm.$emit("save-blocked", true), () => editor().vm.$emit("save-blocked", false)],
  ];
  /** Sets one of the strip's "not saved" lines as the app holds it: each is reached only through a chain of saves. */
  const holds = (name: "keptMark" | "notOpened" | "waitShown", value: unknown) => () => {
    (wrapper.vm.$ as unknown as { setupState: Record<string, unknown> }).setupState[name] = value;
  };
  lines.push(
    ["a note that came back without its unsaved text", holds("keptMark", "a.md is back, but your unsaved text is kept here"), holds("keptMark", null)],
    ["another note not opened", holds("notOpened", true), holds("notOpened", false)],
  );
  describe.each(lines)("TC-234: with %s", (_, stand, lift) => {
    it.each(Object.entries(CAUSES))("the open panel follows the line, cause %s", async (cause, words) => {
      await open();
      await status({ behind: cause });
      await toggle().trigger("click");
      const notes = cause === "disk_full" || cause === "read_only" ? SAFE_WRITING : SAFE;
      expect(paragraphs()).toEqual([SECOND, words, notes]);
      stand();
      await flushPromises();
      expect(paragraphs()).toEqual([UNSAVED, SECOND, words]);
      expect(panel().text()).not.toContain("does not harm"); // no line about the saved notes
      expect(panel().text()).not.toContain("are safe");
      const dot = panel().get('[data-testid="behind-unsaved"] .index-behind-dot');
      expect(dot.attributes("aria-hidden")).toBe("true");
      expect(toggle().element.parentElement!.classList).toContain("index-behind-short");
      // The index state's text holds the place: not read, and no part of the button. Widths: strip-layout.
      const space = wrapper.get(".index-behind-space");
      expect(space.text()).toBe("index: ready \u00b7 12 notes");
      expect(space.attributes("aria-hidden")).toBe("true");
      expect(toggle().element.contains(space.element)).toBe(false);
      lift();
      await flushPromises();
      expect(wrapper.find(".index-behind-space").exists()).toBe(false);
      expect(paragraphs()).toEqual([SECOND, words, notes]);
    });
  });

  it("TC-234: a save that is waited for counts as a not-saved line, with its own dot, until the wait goes", async () => {
    await open();
    await status({ behind: "locked" });
    await toggle().trigger("click");
    const wait = { line: "vault not switched yet: still saving a.md", words: [], button: "Stay in this vault", seq: 1, focus: false };
    holds("waitShown", wait)();
    await flushPromises();
    expect(toggle().element.parentElement!.classList).toContain("index-behind-short");
    expect(paragraphs()).toEqual([UNSAVED, SECOND, CAUSES.locked]);
    expect(panel().text()).not.toContain("does not harm");
    const dot = () => panel().get('[data-testid="behind-unsaved"] .index-behind-dot').classes();
    expect(dot()).toContain("pending");
    // A save that is blocked besides: something has failed, and the dot says so.
    editor().vm.$emit("save-blocked", true);
    await flushPromises();
    expect(dot()).not.toContain("pending");
    editor().vm.$emit("save-blocked", false);
    editor().vm.$emit("save-outcome", io as never);
    await flushPromises();
    expect(dot()).not.toContain("pending");
    editor().vm.$emit("save-outcome", written as never);
    holds("waitShown", null)(); // *Stay*
    await flushPromises();
    expect(toggle().element.parentElement!.classList).not.toContain("index-behind-short");
    expect(paragraphs()).toEqual([SECOND, CAUSES.locked, SAFE]);
  });

  it("TC-234: changes lost with a closed vault leave the line about the saved notes, and the strip's words whole", async () => {
    await open();
    await status({ behind: "locked" });
    await toggle().trigger("click");
    editor().vm.$emit("save-lost", "gone.md" as never);
    await flushPromises();
    expect(wrapper.get('[data-testid="save-failure-lines"]').text()).toContain("gone.md");
    expect(paragraphs()).toEqual([SECOND, CAUSES.locked, SAFE]);
    expect(find("behind-unsaved").exists()).toBe(false);
    expect(toggle().element.parentElement!.classList).not.toContain("index-behind-short");
  });

  it.each([
    ["rebuilding", { kind: "rebuilding", reason: "no_index", done: 0, total: 1, walk_complete: false }],
    ["opening", { kind: "opening", reason: null }],
    ["unavailable", { kind: "unavailable", message: "x", path: "/p" }],
  ])("TC-235: nothing of it while the state is %s", async (_, state) => {
    await open();
    await status({ behind: "locked" });
    expect(toggle().exists()).toBe(true);
    await status({ behind: "locked", state });
    expect(toggle().exists()).toBe(false);
    expect(panel().exists()).toBe(false);
  });

  it("TC-235: the counts beside it are unchanged, and unread notes alone do not make it", async () => {
    await open();
    const counts = { unread_notes: 3, refused_names: 2, not_local: 1 };
    await status(counts);
    const strip = () => [".refused-count", ".not-local-count"].map((selector) => wrapper.get(selector).text());
    const before = strip();
    expect(before.join("")).not.toBe("");
    expect(toggle().exists()).toBe(false);
    await status({ ...counts, behind: "other" });
    expect(toggle().exists()).toBe(true);
    expect(strip()).toEqual(before);
  });

  it("TC-235: a status as the contract has it shows search behind and the unread notes, both", async () => {
    await open();
    const sent: IndexStatus = {
      vault_id: "A",
      state: { kind: "ready", note_count: 12 },
      since_process_start_ms: 1,
      behind: "other",
      unread_notes: 3,
    };
    handlers.get("index://status")!({ payload: sent });
    await flushPromises();
    expect(toggle().get(".index-off-words").text()).toBe(IS_BEHIND);
    expect(wrapper.get(".refused-count").text()).toContain("3 notes not read");
  });

  it("TC-236: one quiet line above the results and above No matches, which goes without them going", async () => {
    const item = { path: "A.md", title: "A", snippet: "x", kind: "note", location: null, sidecar_path: null };
    let items: unknown[] = [item];
    const search = vi.fn(async () => ({ kind: "ready", value: { kind: "hits", items } }));
    const ipc = { search, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    wrapper = mount(SearchPanel, { props: { ipc, indexState: READY as never, behind: true } });
    const run = async (query: string) => {
      await wrapper.get('[data-testid="search-input"]').setValue(query);
      await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
      await flushPromises();
    };
    const above = (selector: string) => {
      const line = find("search-behind").element;
      return !!(line.compareDocumentPosition(wrapper.get(selector).element) & Node.DOCUMENT_POSITION_FOLLOWING);
    };
    await run("budget");
    expect(find("search-behind").text()).toBe(IN_SEARCH);
    expect(find("search-behind").classes()).toContain("serat-search-note"); // text-secondary
    expect(find("search-behind").element.closest("[aria-live], [role=status]")).toBeNull();
    expect(above('[data-testid="search-results"]')).toBe(true);
    await wrapper.setProps({ behind: false });
    expect(find("search-behind").exists()).toBe(false);
    expect(wrapper.findAll(".serat-hit")).toHaveLength(1);
    expect(search).toHaveBeenCalledTimes(1);
    items = [];
    await wrapper.setProps({ behind: true });
    await run("nothing");
    expect(above('[data-testid="search-none"]')).toBe(true);
  });

  it("TC-236: the search panel in the app gets the line, and backlinks do not", async () => {
    await open();
    await status({ behind: "locked" });
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "F", ctrlKey: true, shiftKey: true, bubbles: true }));
    await flushPromises();
    expect(wrapper.getComponent(SearchPanel).props("behind")).toBe(true);
    expect(wrapper.get("#pane-context").text()).not.toContain(IN_SEARCH); // nothing searched yet
    await status();
    expect(wrapper.getComponent(SearchPanel).props("behind")).toBe(false);
  });

  it("TC-237: spoken when it appears and when it clears, and again only after five minutes", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(0);
    await open();
    await status();
    expect(said()).toBe("");
    await status({ behind: "locked" });
    expect(said()).toBe(`${MAY_MISS}.`);
    await status({ behind: "disk_full" });
    expect(said()).toBe(`${MAY_MISS}.`); // the region is not written again
    await status();
    expect(said()).toBe("Search has caught up.");
    vi.setSystemTime(4 * 60_000 + 59_000);
    await status({ behind: "locked" });
    expect(said()).toBe("");
    await status();
    expect(said()).toBe("");
    vi.setSystemTime(5 * 60_000);
    await status({ behind: "locked" });
    expect(said()).toBe(`${MAY_MISS}.`);
    await status();
    expect(said()).toBe("Search has caught up.");
    expect(wrapper.get(".marks").text()).toBe("");
  });

  const REBUILDING = { kind: "rebuilding", reason: "corrupt", done: 0, total: 1, walk_complete: false };
  const WARNING = `${MAY_MISS}.`;
  const CAUGHT_UP = "Search has caught up.";
  const behind = { behind: "locked" };
  const words = { vault_folder: "missing" };
  const openAt = async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(0);
    await open();
    await status(behind);
    expect(said()).toBe(WARNING);
  };
  /** A status, and what the region then holds. */
  const then = async (extra: object, text: string) => {
    await status(extra);
    expect(said()).toBe(text);
  };

  it.each([
    ["inside", 60_000, ""],
    ["after", 5 * 60_000, WARNING],
  ])("TC-237: leaving Ready drops the answer for good, and the five minutes still run (%s them)", async (_, at, warning) => {
    await openAt();
    await then({ state: REBUILDING }, "");
    await then({}, "");
    vi.setSystemTime(at);
    await then(behind, warning);
    await then({}, warning && CAUGHT_UP);
  });

  it.each(["B", "A"])("TC-237: opening vault %s forgets the five minutes and the answer owed", async (vault) => {
    await openAt();
    handlers.get("vault://opened")!({ payload: { vault_id: vault, root: "/w", index: null } });
    await flushPromises();
    expect(toggle().exists()).toBe(false);
    expect(said()).toBe("");
    const put = async (extra: object) => {
      handlers.get("index://status")!({ payload: { vault_id: vault, state: READY, ...extra } });
      await flushPromises();
    };
    await put({});
    expect(said()).toBe(""); // nothing for the one left behind
    await put(behind);
    expect(said()).toBe(WARNING);
  });

  it("TC-235: under the vault folder's words there is no item, no line and nothing spoken", async () => {
    await openAt();
    expect(toggle().exists()).toBe(true);
    await then({ ...behind, ...words }, "");
    expect(toggle().exists()).toBe(false);
    expect(panel().exists()).toBe(false);
    // `behind` gone meanwhile: the answer is dropped, also for the next time it clears.
    await then(words, "");
    await then({}, "");
    await then(behind, "");
    await then({}, "");
  });

  it("TC-235: still behind when the words leave: on screen again, silent within five minutes, and answered", async () => {
    await openAt();
    await then({ ...behind, ...words }, "");
    vi.setSystemTime(60_000);
    await then(behind, "");
    expect(toggle().exists()).toBe(true);
    await then({}, CAUGHT_UP);
  });

  it("TC-235: the words and behind leaving in one status speak nothing", async () => {
    await openAt();
    await then({ ...behind, ...words }, "");
    await then({}, "");
  });

  it("TC-235: a warning never yet spoken is spoken when the words leave", async () => {
    await open();
    await then({ ...behind, ...words }, "");
    expect(toggle().exists()).toBe(false);
    await then(behind, WARNING);
    expect(toggle().exists()).toBe(true);
  });

  // A warning held back by the five minutes is spoken at their end (index-state-copy.md, *Spoken*).
  const FIVE = 5 * 60_000;
  /** Spoken at 0 and answered; behind again at one minute, which is held back. */
  const heldBack = async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    vi.setSystemTime(0);
    await open();
    await then(behind, WARNING);
    await then({}, CAUGHT_UP);
    await vi.advanceTimersByTimeAsync(60_000);
    await then(behind, "");
  };
  const until = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms - Date.now());
    await flushPromises();
  };
  const otherVault = async (vault: string) => {
    handlers.get("vault://opened")!({ payload: { vault_id: vault, root: "/w", index: null } });
    await flushPromises();
  };

  it("TC-237: the warning held back is spoken once when the five minutes end, and is then answered", async () => {
    await heldBack();
    await until(FIVE - 1);
    expect(said()).toBe("");
    await until(FIVE);
    expect(said()).toBe(WARNING);
    await then({}, CAUGHT_UP);
    // It started a new five minutes, counted from when it was spoken.
    await until(FIVE + 60_000);
    await then(behind, "");
    await until(2 * FIVE - 1);
    expect(said()).toBe("");
    await until(2 * FIVE);
    expect(said()).toBe(WARNING);
  });

  it.each([
    ["behind clearing", () => status()],
    ["the state leaving Ready", () => status({ ...behind, state: REBUILDING })],
    ["the vault folder's words", () => status({ ...behind, ...words })],
    ["another vault", () => otherVault("B")],
  ])("TC-237: %s before the five minutes end cancels it", async (_, go) => {
    await heldBack();
    await go();
    await until(2 * FIVE);
    expect(said()).toBe("");
  });

  it("TC-237: back in Ready inside the five minutes, it is held back again and spoken at their end", async () => {
    await heldBack();
    await then({ state: REBUILDING }, "");
    await then(behind, "");
    await until(FIVE);
    expect(said()).toBe(WARNING);
  });

  it("TC-237: none is added while a warning is still owed its answer", async () => {
    await openAt();
    vi.useRealTimers();
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    vi.setSystemTime(0);
    await then({ ...behind, ...words }, "");
    await then(behind, "");
    await until(2 * FIVE);
    expect(said()).toBe("");
  });

  const goings: [string, () => Promise<void>][] = [
    ["behind clearing", () => status()],
    ["the state leaving Ready", () => status({ ...behind, state: REBUILDING })],
    ["the vault folder's words", () => status({ ...behind, ...words })],
    [
      "another vault",
      async () => {
        handlers.get("vault://opened")!({ payload: { vault_id: "B", root: "/w", index: null } });
        await flushPromises();
      },
    ],
  ];
  it.each(goings)("TC-238: with focus in the panel, %s closes it and leaves focus off <body>", async (name, go) => {
    await open();
    await status(behind);
    await toggle().trigger("click");
    (panel().element as HTMLElement).focus();
    expect(document.activeElement).toBe(panel().element);
    await go();
    expect(panel().exists()).toBe(false);
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement!.matches("main.workspace")).toBe(true); // no note is open
    if (name === "behind clearing") expect(find("index-state").exists()).toBe(true);
  });

  const covers: [string, () => Promise<string>][] = [
    [
      "a viewer",
      async () => {
        wrapper.findComponent(FileTree).vm.$emit("open", { path: "p.png", newTab: false, keepFocus: true });
        await flushPromises();
        return ".editor-column";
      },
    ],
    [
      "the online-only pane",
      async () => {
        useHydrationStore().offer("far.md");
        await flushPromises();
        return ".editor-column";
      },
    ],
  ];
  it.each(covers)("TC-238: with %s and no note, focus that was in the panel goes to it", async (name, show) => {
    await open();
    const column = await show();
    await status(behind);
    await toggle().trigger("click");
    (panel().element as HTMLElement).focus();
    await status();
    const at = document.activeElement!;
    expect(at, name).not.toBe(document.body);
    expect(at.closest(column), name).not.toBeNull();
  });

  it.each([
    ["a note open", true],
    ["no note", false],
  ])("TC-238: Esc returns to the button, and clearing leaves focus off <body>, with %s", async (_, note) => {
    await open();
    if (note) {
      const vm = editor().vm as unknown as { loadNote: (t: string, p: string, h: string) => Promise<boolean> };
      await vm.loadNote("a\n", "a.md", "h0");
      const { useVaultStore } = await import("@/stores/vault");
      useVaultStore().setOpenBuffer("a.md", "h0");
    }
    await status({ behind: "locked" });
    const button = toggle().element as HTMLButtonElement;
    await toggle().trigger("click");
    expect(document.activeElement).toBe(button);
    (panel().element as HTMLElement).focus();
    expect(document.activeElement).toBe(panel().element);
    await press(panel().element, "Escape");
    expect(panel().isVisible()).toBe(false);
    expect(document.activeElement).toBe(button);

    await toggle().trigger("click");
    (panel().element as HTMLElement).focus();
    await status();
    expect(panel().exists()).toBe(false);
    expect(find("index-state").exists()).toBe(true);
    const at = document.activeElement!;
    expect(at).not.toBe(document.body);
    if (note) expect(at.closest(".editor-column")).not.toBeNull();
    else expect(at.matches("main.workspace")).toBe(true);

    // Focus elsewhere is not moved.
    await status({ behind: "locked" });
    const elsewhere = find("theme-switch").element as HTMLElement;
    elsewhere.focus();
    await status();
    expect(document.activeElement).toBe(elsewhere);
  });
});
