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

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push([cmd, args]);
    switch (cmd) {
      case "unread_notes_list": {
        if (listFails) return Promise.reject({ kind: "io", path: "", message: "no" });
        if (listNotReady) return Promise.resolve({ kind: "not_ready" });
        const { offset, limit } = args as { offset: number; limit: number };
        return Promise.resolve({ kind: "ready", value: { total: notes.length, entries: notes.slice(offset, offset + limit) } });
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
