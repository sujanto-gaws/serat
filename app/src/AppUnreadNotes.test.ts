// Notes Serat could not read in the App (unread-notes.md; #402, #404; US-05, FR-NAV-01, FR-NAV-02,
// FR-VLT-01, NFR-USE-01): the strip item and its panel, shared with names not shown, and the search line.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { UnreadNote } from "@/ipc/generated/UnreadNote";

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler[]>();
const calls: Array<[string, Record<string, unknown>]> = [];
let notes: UnreadNote[] = [];
let names: Array<{ path: string; reason: string }> = [];
let listFails = false;
let listNotReady = false;
/** Answers kept back, to be given when the test says. */
let held: Array<{ resolve(v: unknown): void; reject(e: unknown): void }> | null = null;
let savesRefused = false;
/** How long the two lists take to answer. */
let slowMs = 0;
let files = 1;
const later = <T,>(answer: T): Promise<T> => (slowMs ? new Promise((r) => setTimeout(() => r(answer), slowMs)) : Promise.resolve(answer));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push([cmd, args]);
    if (held && (cmd === "unread_notes_list" || cmd === "not_local_list")) {
      return new Promise((resolve, reject) => held!.push({ resolve, reject }));
    }
    switch (cmd) {
      case "save_patch":
        return savesRefused ? Promise.reject({ kind: "not_writable", path: args.path }) : new Promise(() => {});
      case "not_local_list": {
        const { offset, limit } = args as { offset: number; limit: number };
        const all = Array.from({ length: files }, (_, i) => ({ path: files === 1 ? "new.jpg" : `${i}.jpg`, size: 1, kind: "asset" }));
        return later({ kind: "ready", value: { total: files, entries: all.slice(offset, offset + limit) } });
      }
      case "unread_notes_list": {
        if (listFails) return Promise.reject({ kind: "io", path: "", message: "no" });
        if (listNotReady) return Promise.resolve({ kind: "not_ready" });
        const { offset, limit } = args as { offset: number; limit: number };
        return later({ kind: "ready", value: { total: notes.length, entries: notes.slice(offset, offset + limit) } });
      }
      case "refused_names":
        return Promise.resolve(names);
      case "search":
        return Promise.resolve({ kind: "ready", value: { kind: "hits", items: [] } });
      case "read_file":
        return Promise.resolve({ path: args.path, text: `text of ${String(args.path)}\n`, hash: "h1" });
      case "note_opened":
      case "note_closed":
      case "open_tree":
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
  listen: vi.fn((name: string, handler: Handler) => {
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return Promise.resolve(() => undefined);
  }),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");

const note = (path: string, reason = "parser_failed"): UnreadNote => ({ path, reason: reason as UnreadNote["reason"] });
let wrapper: VueWrapper;
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const all = (id: string) => wrapper.findAll(`[data-testid="${id}"]`);
const button = () => find("refused-names");
const panel = () => find("refused-panel");
const heading = () => panel().find("h2").text();
const sections = () => panel().findAll("h3").map((h) => h.text());
const said = () => find("refused-status").text();
const listCalls = () => calls.filter(([cmd]) => cmd === "unread_notes_list");
const emit = (name: string, payload: unknown) => handlers.get(name)?.forEach((h) => h({ payload }));
const wait = async (ms = 0) => {
  await vi.advanceTimersByTimeAsync(ms);
  await flushPromises();
};
type Facts = { unread_notes?: number; refused_names?: number; not_local?: number };
async function status(facts: Facts, state: Record<string, unknown> = { kind: "ready", note_count: 3 }): Promise<void> {
  emit("index://status", { vault_id: "v1", state, ...facts });
  await wait();
}
const changed = async () => {
  emit("index://changed", { vault_id: "v1" });
  await wait(600);
};
async function openPanel(): Promise<void> {
  (button().element as HTMLElement).focus();
  await button().trigger("click");
  await wait();
}
async function escape(): Promise<void> {
  await panel().trigger("keydown", { key: "Escape" });
  await wait(200);
}
async function chord(key: string, shift = false): Promise<void> {
  window.dispatchEvent(new KeyboardEvent("keydown", { key, code: `Key${key.toUpperCase()}`, ctrlKey: true, shiftKey: shift }));
  await wait();
}
async function search(query: string): Promise<void> {
  await chord("F", true);
  await find("search-input").setValue(query);
  await find("search-input").trigger("keydown", { key: "Enter" });
  await wait();
}
/** Runs a command from the palette, or answers why it cannot run. */
async function palette(name: string): Promise<string | null> {
  await chord("k");
  const input = wrapper.find('[data-testid="command-palette"] input');
  await input.setValue(name);
  await input.trigger("keydown", { key: "Enter" });
  await wait(10);
  const reason = find("palette-reason");
  return reason.exists() ? reason.text() : null;
}

beforeEach(async () => {
  vi.useFakeTimers();
  handlers.clear();
  calls.length = 0;
  notes = [note("a/one.md"), note("b.md", "not_utf8"), note("c.md", "not_readable")];
  names = [{ path: "x:y.md", reason: "contains a `:`" }];
  listFails = listNotReady = false;
  held = null;
  savesRefused = false;
  slowMs = 0;
  files = 1;
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await wait();
});
afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
/** Every window is small: both side panes are flyovers. */
function smallWindow(): void {
  window.matchMedia = ((query: string) => ({ matches: query.includes("max-width"), media: query, addEventListener() {}, removeEventListener() {} })) as never;
}
afterEach(() => delete (window as unknown as { matchMedia?: unknown }).matchMedia);

describe("the strip item", () => {
  it.each([
    [{ unread_notes: 1 }, "1 note not read"],
    [{ unread_notes: 4 }, "4 notes not read"],
    [{ unread_notes: 0, refused_names: 2 }, "2 names not shown"],
    [{ refused_names: 2 }, "2 names not shown"],
  ])("reads %o as '%s'", async (facts, text) => {
    await status(facts);
    expect(button().text()).toBe(text);
    await wait(1100);
    expect(said()).toBe(text);
  });

  it.each([
    [1, 1, "1 name, 1 note left out"],
    [3, 2, "3 names, 2 notes left out"],
  ])("with %i names and %i notes counts them apart, with a short form and the full one as its title", async (n, u, text) => {
    await status({ refused_names: n, unread_notes: u });
    expect(button().find(".left-out-full").text()).toBe(text);
    expect(button().find(".left-out-short").text()).toBe("Left out");
    expect(button().attributes("title")).toBe(text);
    await wait(1100);
    expect(said()).toBe(text);
  });

  it("says '1000 or more' for names at the cap", async () => {
    await status({ refused_names: 1000, unread_notes: 2 });
    expect(button().find(".left-out-full [aria-hidden]").text()).toBe("1000+ names, 2 notes left out");
    expect(button().find(".left-out-full .sr-only").text()).toBe("1000 or more names, 2 notes left out");
  });

  it.each([
    ["rebuilding", { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true }],
    ["unavailable", { kind: "unavailable", message: "no" }],
    ["opening", { kind: "opening" }],
  ])("counts notes only while the index is ready, not while %s", async (_name, state) => {
    await status({ unread_notes: 2 });
    await status({ unread_notes: 2 }, state);
    expect(button().exists()).toBe(false);
  });

  it("goes when there is nothing to count", async () => {
    await status({ unread_notes: 2 });
    await status({ unread_notes: 0 });
    expect(button().exists()).toBe(false);
  });
});

describe("the panel", () => {
  it("with refused names alone is as it was", async () => {
    await status({ refused_names: 1, unread_notes: 0 });
    await openPanel();
    expect(heading()).toBe("Names not shown");
    expect(sections()).toEqual([]);
    expect(find("unread-section").exists()).toBe(false);
    expect(listCalls()).toEqual([]);
    expect(panel().attributes("aria-describedby")).toBe("refused-sentence");
    await status({ refused_names: 1 }, { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true });
    await wait(600);
    expect(panel().text()).not.toContain("Notes are not counted yet");
  });

  it("lists the notes with their reasons, and Open except for bytes that are not UTF-8", async () => {
    notes.push(note("d.md", "something_new"));
    await status({ unread_notes: 4 });
    await openPanel();
    expect(document.activeElement).toBe(panel().element);
    expect(heading()).toBe("Notes Serat could not read");
    expect(sections()).toEqual([]);
    expect(find("unread-sentence").text()).toBe(
      "Serat could not read the text in 4 notes. Search, backlinks and queries may miss them. They are in the file tree. Reading them changed nothing.",
    );
    expect(panel().attributes("aria-describedby")).toBe("unread-sentence");
    expect(all("unread-path").map((p) => p.text())).toEqual(["a/one.md", "b.md", "c.md", "d.md"]);
    expect(all("unread-reason").map((r) => r.text())).toEqual([
      "Serat failed to read it. This is a fault in Serat, not in your note.",
      "It is not UTF-8 text, so Serat cannot open it either. Save it as UTF-8 in another app.",
      "The disk did not let Serat read it. It may open now. It can stay listed until the file changes or the vault is opened again.",
      "Serat could not read it.",
    ]);
    expect(all("unread-open").map((b) => b.attributes("aria-label"))).toEqual(["Open a/one.md", "Open c.md", "Open d.md"]);
    expect(panel().text()).toContain("A note leaves this list when Serat has read it.");
    expect(calls.filter(([cmd]) => cmd === "refused_names")).toEqual([]);
  });

  it("says it of one note", async () => {
    notes = [note("a.md")];
    await status({ unread_notes: 1 });
    await openPanel();
    expect(find("unread-sentence").text()).toBe(
      "Serat could not read the text in this note. Search, backlinks and queries may miss it. It is in the file tree. Reading it changed nothing.",
    );
  });

  it("shows a hostile path as text, its control characters escaped", async () => {
    notes = [note("<b>\u202Egpj.md")];
    await status({ unread_notes: 1 });
    await openPanel();
    expect(find("unread-path").text()).toBe("<b>\u27E8U+202E\u27E9gpj.md");
    expect(find("unread-path").find("b").exists()).toBe(false);
  });

  it("has two sections with both kinds, notes first", async () => {
    await status({ refused_names: 1, unread_notes: 3 });
    await openPanel();
    expect(heading()).toBe("Left out");
    expect(sections()).toEqual(["Not read", "Not shown"]);
    const html = panel().html();
    expect(html.indexOf("unread-row")).toBeLessThan(html.indexOf("refused-list"));
  });

  it("opens the note, with focus in the editor", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    await all("unread-open")[1].trigger("click");
    await wait(50);
    expect(panel().exists()).toBe(false);
    const editor = wrapper.findComponent(CodeMirrorEditor).vm as unknown as { getText(): string };
    expect(editor.getText()).toBe("text of c.md\n");
    expect((editor as unknown as { getView(): { hasFocus: boolean } }).getView().hasFocus).toBe(true);
  });

  it("returns focus to the strip button on Esc", async () => {
    await status({ unread_notes: 1 });
    await openPanel();
    await escape();
    expect(panel().exists()).toBe(false);
    expect(document.activeElement).toBe(button().element);
  });

  it("pages a long list", async () => {
    notes = Array.from({ length: 501 }, (_, i) => note(`${String(i).padStart(3, "0")}.md`, "not_utf8"));
    await status({ unread_notes: 501 });
    await openPanel();
    expect(all("unread-row")).toHaveLength(500);
    expect(find("unread-range").text()).toBe("Showing 1–500 of 501");
    await find("unread-next").trigger("click");
    await wait();
    expect(all("unread-path").map((p) => p.text())).toEqual(["500.md"]);
    notes = notes.slice(0, 3);
    await status({ unread_notes: 3 });
    await wait(600);
    expect(all("unread-row")).toHaveLength(3);
    expect(find("unread-range").exists()).toBe(false);
  });

  it("asks again when the count changes and on every index change, together", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    notes = [note("z.md")];
    emit("index://changed", { vault_id: "v1" });
    emit("index://changed", { vault_id: "v1" });
    await changed();
    expect(listCalls()).toHaveLength(2);
    expect(all("unread-path").map((p) => p.text())).toEqual(["z.md"]);
    notes = [note("y.md"), note("z.md")];
    await status({ unread_notes: 2 });
    await wait(600);
    expect(listCalls()).toHaveLength(3);
    expect(all("unread-row")).toHaveLength(2);
  });

  it("is not put off for ever by a stream of changes", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    for (let i = 0; i < 10; i += 1) {
      emit("index://changed", { vault_id: "v1" });
      await wait(200);
    }
    expect(listCalls().length).toBeGreaterThan(2);
  });

  it("does not ask while it is closed", async () => {
    await status({ unread_notes: 3 });
    await changed();
    expect(listCalls()).toEqual([]);
  });

  it("keeps focus in the panel when the row holding it goes", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    (all("unread-open")[0].element as HTMLElement).focus();
    notes = [note("c.md")];
    await status({ unread_notes: 1 });
    await wait(600);
    expect(document.activeElement).toBe(panel().element);
  });

  it.each([
    [0, "Nothing to show here."],
    [1, "Nothing to show here."],
  ])("says so when nothing is left, with %i names before", async (before, text) => {
    names = before ? names : [];
    await status({ unread_notes: 1, refused_names: before });
    notes = [note("a.md")];
    await openPanel();
    notes = [];
    names = [];
    await status({ unread_notes: 0, refused_names: 0 });
    await wait(600);
    expect(find("unread-nothing").text()).toBe(text);
    expect(panel().text()).not.toContain("Every name in this vault can be shown");
    expect(panel().exists()).toBe(true);
  });

  it("clears the rows when the count goes absent, says so, and drops a late reply", async () => {
    await status({ unread_notes: 3, refused_names: 1 });
    await openPanel();
    const rebuilding = { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true };
    emit("index://changed", { vault_id: "v1" });
    await status({ refused_names: 1 }, rebuilding);
    await wait(600);
    expect(all("unread-row")).toEqual([]);
    expect(find("unread-uncounted").text()).toBe("Notes are not counted yet.");
    expect(find("refused-list").exists()).toBe(true);
    await status({ unread_notes: 3, refused_names: 1 });
    await wait();
    expect(all("unread-row")).toHaveLength(3);
    expect(find("unread-uncounted").exists()).toBe(false);
  });

  it("says the notes are not counted when the list is not ready", async () => {
    listNotReady = true;
    await status({ unread_notes: 3 });
    await chord("k");
    await chord("k");
    await palette("Show notes Serat could not read");
    expect(find("unread-uncounted").exists()).toBe(true);
  });

  it("offers Retry after a failed load", async () => {
    listFails = true;
    await status({ unread_notes: 3 });
    await openPanel();
    expect(find("unread-failed").text()).toBe("Couldn't load the list.");
    listFails = false;
    await find("unread-retry").trigger("click");
    await wait();
    expect(all("unread-row")).toHaveLength(3);
    expect(find("unread-failed").exists()).toBe(false);
  });

  it("closes with the vault", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    emit("vault://opened", { vault_id: "v2", vault: "/w", root: "/w", name: "w" });
    await wait(200);
    expect(panel().exists()).toBe(false);
    expect(button().exists()).toBe(false);
  });
});

describe("the palette command", () => {
  it.each([
    [undefined, "Notes are not counted yet"],
    [0, "No notes to show"],
  ])("cannot run with a count of %s", async (count, reason) => {
    await status({ unread_notes: count, refused_names: 0 });
    expect(await palette("Show notes Serat could not read")).toBe(reason);
  });

  it("opens the panel", async () => {
    await status({ unread_notes: 3 });
    expect(await palette("Show notes Serat could not read")).toBeNull();
    expect(panel().exists()).toBe(true);
    expect(all("unread-row")).toHaveLength(3);
  });
});

describe("the line under search results", () => {
  const show = () => find("search-unread-show");

  it.each([
    [1, "Search does not look inside 1 note Serat could not read.", "Show it"],
    [2, "Search does not look inside 2 notes Serat could not read.", "Show them"],
  ])("for %i comes before the online-only line, its button described by it", async (count, sentence, label) => {
    await status({ unread_notes: count, not_local: 1, refused_names: 5 });
    await search("needle");
    const line = find("search-unread");
    expect(line.find("span").text()).toBe(sentence);
    expect(show().text()).toBe(label);
    expect(wrapper.find(`#${show().attributes("aria-describedby")}`).text()).toBe(sentence);
    expect(line.attributes("role")).toBeUndefined();
    expect(line.element.nextElementSibling).toBe(find("search-online-only").element);
  });

  it.each([0, undefined])("is not there with a count of %s", async (count) => {
    await status({ unread_notes: count, refused_names: 3 });
    await search("needle");
    expect(find("search-none").exists()).toBe(true);
    expect(find("search-unread").exists()).toBe(false);
  });

  it("opens the panel, and focus returns to the button or else the search field", async () => {
    await status({ unread_notes: 2 });
    await search("needle");
    (show().element as HTMLElement).focus();
    await show().trigger("click");
    await wait();
    expect(document.activeElement).toBe(panel().element);
    await escape();
    expect(document.activeElement).toBe(show().element);

    await show().trigger("click");
    await wait();
    await status({ unread_notes: 0 });
    await escape();
    expect(document.activeElement).toBe(find("search-input").element);
  });

  it("returns focus to the strip button when the search panel has closed", async () => {
    await status({ unread_notes: 2 });
    await search("needle");
    await show().trigger("click");
    await wait();
    wrapper.findComponent({ name: "SearchPanel" }).vm.$emit("close");
    await wait();
    await escape();
    expect(document.activeElement).toBe(button().element);
  });
});

// The designer's rulings on what the spec left open (unread-notes.md, "Loading and failure, notes",
// "Announcements", "The panel's description", `Open`).
describe("as ruled", () => {
  const inPanel = () => find("refused-panel-status").text();
  const described = () => wrapper.find(`#${panel().attributes("aria-describedby")}`);
  const rebuilding = { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true };

  it("says a later failed load could not refresh the list, over its rows", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    listFails = true;
    await changed();
    expect(find("unread-failed").text()).toBe("Couldn't refresh the list. It may be out of date.");
    expect(all("unread-row")).toHaveLength(3);
    expect(find("unread-retry").exists()).toBe(true);
    await wait(200);
    expect(inPanel()).toBe("Couldn't refresh the list. It may be out of date.");
    listFails = false;
    await changed();
    expect(inPanel()).toBe("");
  });

  it("has one region, mounted empty and filled afterwards, that does not repeat a changed number", async () => {
    await status({ unread_notes: 3 });
    await button().trigger("click");
    await flushPromises();
    expect(all("unread-row")).toHaveLength(3); // the answer is here already
    expect(inPanel()).toBe("");
    const region = find("refused-panel-status").element;
    await wait(200);
    expect(inPanel()).toContain("in 3 notes");
    expect(panel().findAll('[role="status"]')).toHaveLength(1);
    notes = notes.slice(1);
    await status({ unread_notes: 2 });
    await wait(600);
    expect(find("unread-sentence").text()).toContain("in 2 notes");
    expect(inPanel()).toContain("in 3 notes"); // the same text: nothing new is spoken
    notes = [];
    await status({ unread_notes: 0 });
    await wait(600);
    expect(inPanel()).toBe("Nothing to show here.");
    expect(find("refused-panel-status").element).toBe(region);
  });

  it("fills the region later with what the panel opens on", async () => {
    await status({ unread_notes: undefined, refused_names: 0 }, rebuilding);
    await status({ unread_notes: undefined });
    await chord("k");
    const input = wrapper.find('[data-testid="command-palette"] input');
    await input.setValue("Show notes Serat could not read");
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();
    // The command is unavailable with no count; the panel is opened as the search line would.
    (wrapper.findComponent({ name: "RefusedNames" }).vm as unknown as { open(o: object): void }).open({ forNotes: true });
    await flushPromises();
    expect(find("unread-uncounted").exists()).toBe(true);
    expect(inPanel()).toBe("");
    await wait(200);
    expect(inPanel()).toBe("Notes are not counted yet.");
  });

  it("is described by the line on screen: a failed first load", async () => {
    listFails = true;
    await status({ unread_notes: 3 });
    await openPanel();
    expect(described().text()).toBe("Couldn't load the list.");
  });

  it("is described by the line on screen: nothing left", async () => {
    await status({ unread_notes: 3 });
    await openPanel();
    expect(described().text()).toContain("in 3 notes");
    notes = [];
    await status({ unread_notes: 0 });
    await wait(600);
    expect(described().text()).toBe("Nothing to show here.");
  });

  it("leaves the flyover open when the open note refuses the switch", async () => {
    smallWindow();
    wrapper.unmount();
    wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
    await wait();
    type Editor = { loadNote(t: string, p: string, h: string): Promise<boolean>; getView(): { dispatch(s: object): void }; getText(): string };
    const editor = wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
    await editor.loadNote("mine\n", "mine.md", "h0");
    editor.getView().dispatch({ changes: { from: 0, insert: "x" } });
    savesRefused = true;
    await status({ unread_notes: 3 });
    await search("needle");
    expect(wrapper.find("main").classes()).toContain("context-open");
    await find("search-unread-show").trigger("click");
    await wait();
    await all("unread-open")[0].trigger("click");
    await wait(50);
    expect(editor.getText()).toBe("xmine\n");
    expect(wrapper.find("main").classes()).toContain("context-open");
    expect(document.activeElement).not.toBe(document.body);
  });
});

describe("Open from the panel the search line opened, in a small window", () => {
  it("leaves one Esc to close both the search and the flyover it had brought up", async () => {
    smallWindow();
    wrapper.unmount();
    wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
    await wait();
    const open = () => wrapper.find("main").classes().includes("context-open");
    await status({ unread_notes: 3 });
    await search("needle");
    await find("search-unread-show").trigger("click");
    await wait();
    await all("unread-open")[0].trigger("click");
    await wait(50);
    expect(open()).toBe(false);
    await wrapper.find('[aria-controls="pane-context"]').trigger("click");
    await wait();
    expect(open()).toBe(true);
    expect(find("search-unread").exists()).toBe(true); // the results again
    await find("search-input").trigger("keydown", { key: "Escape" });
    await wait();
    expect(find("search-panel").exists()).toBe(false);
    expect(open()).toBe(false);
  });
});

// The lists' answers carry no vault id: one that arrives after a switch is dropped.
describe("an answer of the vault that was left", () => {
  const switchVault = async () => {
    emit("vault://opened", { vault_id: "v2", vault: "/w", root: "/w", name: "w" });
    await wait(200);
  };
  const inNewVault = async (facts: Facts) => {
    emit("index://status", { vault_id: "v2", state: { kind: "ready", note_count: 1 }, ...facts });
    await wait(200);
  };
  const oldNotes = { kind: "ready", value: { total: 1, entries: [{ path: "old-secret.md", reason: "parser_failed" }] } };
  const oldFiles = { kind: "ready", value: { total: 1, entries: [{ path: "old-secret.jpg", size: 1, kind: "asset" }] } };

  it.each(["answers", "fails"])("is dropped by the notes' page when it %s late", async (how) => {
    await status({ unread_notes: 3 });
    held = [];
    await openPanel();
    const late = held!;
    expect(late).toHaveLength(1);
    held = null;
    await switchVault();
    await inNewVault({ unread_notes: 1 });
    notes = [note("new.md")];
    await openPanel();
    if (how === "answers") late[0].resolve(oldNotes);
    else late[0].reject({ kind: "io", path: "", message: "closed" });
    await wait(200);
    expect(wrapper.text()).not.toContain("old-secret");
    expect(find("unread-failed").exists()).toBe(false);
    expect(all("unread-path").map((p) => p.text())).toEqual(["new.md"]);
  });

  it.each(["answers", "fails"])("is dropped by the online-only page when it %s late", async (how) => {
    await status({ not_local: 3 });
    held = [];
    await find("not-local-count").trigger("click");
    await wait();
    const late = held!;
    expect(late).toHaveLength(1);
    held = null;
    await switchVault();
    expect(find("not-local-panel").exists()).toBe(false);
    await inNewVault({ not_local: 1 });
    await find("not-local-count").trigger("click");
    await wait();
    if (how === "answers") late[0].resolve(oldFiles);
    else late[0].reject({ kind: "io", path: "", message: "closed" });
    await wait(200);
    expect(wrapper.text()).not.toContain("old-secret");
    expect(find("not-local-failed").exists()).toBe(false);
    expect(wrapper.findAll('[data-testid="not-local-path"]').map((p) => p.text())).toEqual(["new.jpg"]);
  });
});

// The review's findings on the panel, and the same in the online-only list.
describe("paging, slow answers and an empty panel", () => {
  const many = () => Array.from({ length: 501 }, (_, i) => note(`${String(i).padStart(3, "0")}.md`, "not_utf8"));
  const localPanel = () => find("not-local-panel");
  async function openFiles(): Promise<void> {
    (find("not-local-count").element as HTMLElement).focus();
    await find("not-local-count").trigger("click");
    await wait(1000);
  }
  async function press(id: string): Promise<void> {
    (find(id).element as HTMLElement).focus();
    await find(id).trigger("click");
  }

  it("keeps the focus, and Esc, when Next onto the last page disables itself", async () => {
    notes = many();
    await status({ unread_notes: 501 });
    await openPanel();
    await press("unread-next");
    await wait();
    expect(find("unread-next").attributes("disabled")).toBeDefined();
    expect(document.activeElement).toBe(panel().element);
    await escape();
    expect(panel().exists()).toBe(false);
  });

  it("does the same in the online-only list", async () => {
    files = 501;
    await status({ not_local: 501 });
    await openFiles();
    await press("not-local-next");
    await wait();
    expect(find("not-local-next").attributes("disabled")).toBeDefined();
    expect(document.activeElement).toBe(localPanel().element);
  });

  it("shows rows under steady changes although each answer is slower than the gap between them", async () => {
    slowMs = 800;
    await status({ unread_notes: 3 });
    await button().trigger("click");
    for (let i = 0; i < 4; i += 1) {
      emit("index://changed", { vault_id: "v1" });
      await wait(300);
    }
    expect(all("unread-row")).toHaveLength(3);
  });

  it("shows online-only rows while the count keeps changing and answers are slow", async () => {
    slowMs = 1200;
    files = 3;
    await status({ not_local: 3 });
    await find("not-local-count").trigger("click");
    for (let n = 4; n < 7; n += 1) {
      await status({ not_local: n });
      await wait(700);
    }
    expect(wrapper.findAll('[data-testid="not-local-path"]')).toHaveLength(3);
  });

  it("goes to the next page although a refresh is due", async () => {
    notes = many();
    await status({ unread_notes: 501 });
    await openPanel();
    slowMs = 800;
    emit("index://changed", { vault_id: "v1" });
    await press("unread-next");
    await wait(2500);
    expect(find("unread-range").text()).toBe("Showing 501\u2013501 of 501");
  });

  it("does the same in the online-only list, when the count changes", async () => {
    files = 501;
    await status({ not_local: 501 });
    await openFiles();
    slowMs = 800;
    await status({ not_local: 502 });
    await press("not-local-next");
    await wait(2500);
    expect(find("not-local-range").text()).toBe("Showing 501\u2013501 of 501");
  });

  it.each([
    ["with an empty answer", []],
    ["with the note still in the answer", [note("gone.md")]],
  ])("says there is nothing when the last note is fixed before the first answer, %s", async (_name, first) => {
    await status({ unread_notes: 1 });
    held = [];
    await openPanel();
    const late = held!;
    held = null;
    notes = [];
    await status({ unread_notes: 0 });
    expect(find("unread-nothing").exists()).toBe(false); // a load is in flight
    late[0].resolve({ kind: "ready", value: { total: first.length, entries: first } });
    await wait(1000);
    expect(find("unread-nothing").text()).toBe("Nothing to show here.");
    expect(all("unread-row")).toEqual([]);
    expect(panel().attributes("aria-describedby")).toBe("unread-nothing");
  });

  it.each([
    ["the list is not ready", async () => void (listNotReady = true)],
    ["the count goes absent before any answer", async () => void (held = [])],
  ])("says the notes are not counted when opened from the strip with no names and %s", async (name, arrange) => {
    await status({ unread_notes: 3 });
    await arrange();
    await openPanel();
    if (name.startsWith("the count")) await status({}, { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true });
    await wait(200);
    expect(find("unread-uncounted").text()).toBe("Notes are not counted yet.");
    expect(wrapper.find(`#${panel().attributes("aria-describedby")}`).text()).toBe("Notes are not counted yet.");
    expect(find("refused-panel-status").text()).toBe("Notes are not counted yet.");
  });
});

// #421: a panel opened from the palette with the caret in the editor gives the caret back (NFR-USE-01).
describe("Esc after the palette command, from the editor", () => {
  it.each(["Show notes Serat could not read", "Show names not shown"])("%s", async (command) => {
    await status({ unread_notes: 3, refused_names: 1 });
    type Editor = { loadNote(t: string, p: string, h: string): Promise<boolean>; getView(): { focus(): void; hasFocus: boolean } };
    const editor = wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
    await editor.loadNote("mine\n", "mine.md", "h0");
    editor.getView().focus();
    expect(editor.getView().hasFocus).toBe(true);
    expect(await palette(command)).toBeNull();
    expect(document.activeElement).toBe(panel().element);
    await escape();
    expect(panel().exists()).toBe(false);
    expect(editor.getView().hasFocus).toBe(true);
  });
});

const UNAVAILABLE = { kind: "unavailable", message: "x", path: "/p" };
const REBUILDING = { kind: "rebuilding", reason: "user_requested", done: 1, total: 2, walk_complete: true };

// Code review of version 20 (#402; NFR-USE-01): the strip's button that goes does not take the focus to <body>.
describe("a strip button that goes while it has the focus", () => {
  const focusOn = (id: string) => {
    const at = find(id).element as HTMLElement;
    at.focus();
    expect(document.activeElement).toBe(at);
  };
  const kept = (id: string) => {
    expect(find(id).exists()).toBe(false);
    expect(document.activeElement).not.toBe(document.body);
  };

  it.each([
    ["the index goes off", () => status({}, UNAVAILABLE)],
    ["a rebuild starts", () => status({}, REBUILDING)],
    ["the count falls to 0", () => status({ unread_notes: 0 })],
  ])("notes not read, when %s", async (_, go) => {
    await status({ unread_notes: 3 });
    focusOn("refused-names");
    await go();
    await wait();
    kept("refused-names");
  });

  it("files online only, when the count falls to 0", async () => {
    await status({ not_local: 2 });
    focusOn("not-local-count");
    await status({ not_local: 0 });
    await wait();
    kept("not-local-count");
  });

  it("leaves focus elsewhere where it is", async () => {
    await status({ unread_notes: 3, not_local: 2 });
    focusOn("theme-switch");
    await status({ unread_notes: 0, not_local: 0 });
    await wait();
    expect(document.activeElement).toBe(find("theme-switch").element);
  });
});

// unread-notes.md (#402, #394; NFR-USE-02): only a count that differs from the last one known is spoken.
describe("what the strip item says aloud", () => {
  const spoken = async (facts: Facts, state?: Record<string, unknown>) => {
    await status(facts, state);
    await wait(1100);
    return said();
  };

  it("is left as it was by a count that goes absent and comes back the same", async () => {
    const first = await spoken({ unread_notes: 3, refused_names: 1 });
    expect(first).toBe("1 name, 3 notes left out");
    expect(await spoken({ refused_names: 1 }, REBUILDING)).toBe(first);
    expect(button().text()).toContain("1 name not shown"); // the button follows all the same
    expect(button().text()).not.toContain("notes");
    expect(await spoken({ unread_notes: 3, refused_names: 1 })).toBe(first);
    expect(await spoken({ unread_notes: 2, refused_names: 1 })).toBe("1 name, 2 notes left out");
  });

  it("is left as it was with notes alone, the button gone, and a different number is spoken after", async () => {
    expect(await spoken({ unread_notes: 3 })).toBe("3 notes not read");
    expect(await spoken({}, UNAVAILABLE)).toBe("3 notes not read");
    expect(button().exists()).toBe(false);
    expect(await spoken({ unread_notes: 1 })).toBe("1 note not read");
    expect(await spoken({ unread_notes: 0 })).toBe("");
  });

  it("speaks the names when they change with the notes not counted, and not the old number of notes", async () => {
    await spoken({ unread_notes: 3, refused_names: 1 });
    expect(await spoken({ refused_names: 2 }, REBUILDING)).toBe("2 names not shown");
    expect(await spoken({ unread_notes: 3, refused_names: 2 })).toBe("2 names not shown");
  });

  it("forgets the last counts with the vault", async () => {
    await spoken({ unread_notes: 3 });
    emit("vault://opened", { vault_id: "v2", vault: "/w", root: "/w", name: "w" });
    await wait(1100);
    expect(said()).toBe("");
    emit("index://status", { vault_id: "v2", state: { kind: "ready", note_count: 3 }, unread_notes: 3 });
    await wait(1100);
    expect(said()).toBe("3 notes not read");
  });
});

// unread-notes.md (#402, #394): why none is counted, while search is off and otherwise.
describe("notes not counted", () => {
  it.each([
    ["off", UNAVAILABLE, "Notes are not counted while search is off"],
    ["being rebuilt", REBUILDING, "Notes are not counted yet"],
  ])("with the index %s, the palette and the panel say why", async (_, state, why) => {
    await status({ refused_names: 1 }, state);
    expect(await palette("Show notes Serat could not read")).toBe(why);
    await wrapper.find('[data-testid="command-palette"] input').trigger("keydown", { key: "Escape" });
    await wait(200);
    await status({ unread_notes: 3, refused_names: 1 });
    await openPanel();
    await status({ refused_names: 1 }, state);
    await wait(600);
    expect(find("unread-uncounted").text()).toBe(`${why}.`);
    expect(find("refused-panel-status").text()).toContain(`${why}.`);
  });
});
