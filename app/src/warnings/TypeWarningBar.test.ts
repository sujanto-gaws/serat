// The type warning bar (type-warnings.md; #370; FR-STR-01, FR-STR-02, NFR-PRF-02, NFR-USE-01, NFR-USE-02; US-09).
// Layout (the caret line, the widths) is bench/editor-latency/tests/type-warnings.spec.ts's.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { NoteWarnings } from "@/ipc/generated/NoteWarnings";
import type { TypeWarning } from "@/ipc/generated/TypeWarning";
import TypeWarningBar from "./TypeWarningBar.vue";
import type { WarningsIpc } from "./useNoteWarnings";

const missing = (field: string): TypeWarning => ({ kind: "missing", field });
const answer = (warnings: TypeWarning[], extra: Partial<NoteWarnings> = {}): NoteWarnings => ({
  indexed_hash: "h0",
  type_name: "project",
  check: { kind: "checked" },
  warnings,
  total: warnings.length,
  ...extra,
});
const ready = (value: NoteWarnings | null) => ({ kind: "ready" as const, value });

let wrapper: VueWrapper;
let changed: (e: { vault_id: string; generation: number }) => void;
/** What each path answers now; a function is asked, so that a test can hold or refuse a request. */
let answers: Record<string, unknown>;
const noteWarnings = vi.fn(async ({ path }: { path: string }) => {
  const a = answers[path];
  return typeof a === "function" ? a() : (a ?? ready(null));
});
const ipc = {
  noteWarnings,
  typeRegistry: vi.fn(async () => ({ kind: "ready", value: { types: [], truncated: false } })),
  onIndexChanged: vi.fn(async (handler: typeof changed) => {
    changed = handler;
    return () => undefined;
  }),
} as unknown as WarningsIpc;

beforeEach(() => {
  answers = { "Alpha.md": ready(answer([missing("owner"), missing("due"), missing("x")])) };
  noteWarnings.mockClear();
  vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => (queueMicrotask(() => run(0)), 1));
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
});

async function open(path: string | null = "Alpha.md", props: object = {}): Promise<void> {
  wrapper = mount(TypeWarningBar, {
    props: { path, vaultId: "A", indexKind: "ready", dirty: false, baseHash: () => "h0", view: () => null, ipc, ...props },
    attachTo: document.body,
  });
  await flushPromises();
}
const settle = async () => {
  await new Promise((done) => setTimeout(done, 5));
  await flushPromises();
};
async function indexed(path: string, value: unknown): Promise<void> {
  answers[path] = value;
  changed({ vault_id: "A", generation: 1 });
  await flushPromises();
}
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const bar = () => find("type-warnings");
const words = () => bar().text().replace(/\s+/g, " ");
const live = () => find("type-warnings-live").text();
const key = async (target: Element, k: string) => {
  const event = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  await flushPromises();
  return event;
};
const command = () => (wrapper.vm as unknown as { show: () => Promise<void> }).show();

describe("when the bar is there", () => {
  it("asks on opening a note and shows the first two warnings and how many more", async () => {
    await open();
    expect(noteWarnings.mock.calls).toEqual([[{ path: "Alpha.md" }]]);
    expect(bar().attributes("aria-label")).toBe("Type warnings, Alpha");
    expect(bar().attributes("role")).toBe("region");
    expect(wrapper.get(".tw-first").text()).toBe("owner is missing");
    expect(wrapper.get(".tw-second").text()).toBe("; due is missing");
    expect(wrapper.get(".tw-more-two").text()).toBe("; 1 more");
    expect(find("type-warnings-toggle").text()).toBe("Show all");
    expect(document.activeElement).toBe(document.body); // it takes no focus
  });

  it("has no bar for a note with none, an unread note, or an index that is not ready", async () => {
    answers["Alpha.md"] = ready(answer([]));
    await open();
    expect(bar().exists()).toBe(false);
    await indexed("Alpha.md", ready(null));
    expect(bar().exists()).toBe(false);
    await indexed("Alpha.md", { kind: "not_ready", state: { kind: "opening" } });
    expect(bar().exists()).toBe(false);
  });

  it("goes while the index rebuilds and asks again when it is ready", async () => {
    await open();
    await wrapper.setProps({ indexKind: "rebuilding" });
    expect(bar().exists()).toBe(false);
    await wrapper.setProps({ indexKind: "ready" });
    await flushPromises();
    expect(bar().exists()).toBe(true);
    expect(noteWarnings).toHaveBeenCalledTimes(2);
  });

  it("changes in place on index://changed, goes with the last warning, and ignores another vault", async () => {
    await open();
    const element = bar().element;
    await indexed("Alpha.md", ready(answer([missing("owner"), missing("y")])));
    expect(bar().element).toBe(element);
    expect(words()).toContain("y is missing");
    changed({ vault_id: "B", generation: 1 });
    await flushPromises();
    expect(noteWarnings).toHaveBeenCalledTimes(2);
    await indexed("Alpha.md", ready(answer([])));
    expect(bar().exists()).toBe(false);
  });

  it("keeps the last rows while types update or a request fails, and says which", async () => {
    await open();
    await indexed("Alpha.md", ready(answer([], { check: { kind: "updating" } })));
    expect(words()).toContain("owner is missing");
    expect(words()).toContain("Types are updating.");
    await indexed("Alpha.md", () => Promise.reject(new Error("no")));
    expect(words()).toContain("owner is missing");
    expect(words()).toContain("(as last saved)");
    await indexed("Alpha.md", ready(answer([missing("owner")])));
    expect(words()).not.toContain("(as last saved)");
    expect(words()).not.toContain("Types are updating.");
  });

  it("says (as last saved) while the buffer is dirty or the answer is of another version", async () => {
    let base = "h0";
    await open("Alpha.md", { baseHash: () => base });
    expect(words()).not.toContain("(as last saved)");
    await wrapper.setProps({ dirty: true });
    await settle();
    expect(words()).toContain("(as last saved)");
    base = "h1";
    await wrapper.setProps({ dirty: false, baseMoved: "h1" });
    await settle();
    expect(words()).toContain("(as last saved)"); // the answer is still about h0
    await indexed("Alpha.md", ready(answer([missing("owner")], { indexed_hash: "h1" })));
    expect(words()).not.toContain("(as last saved)");
  });

  it("is hidden under a viewer or the online-only pane, and back with the note", async () => {
    await open();
    await wrapper.setProps({ covered: true });
    expect(bar().exists()).toBe(false);
    await wrapper.setProps({ covered: false });
    expect(bar().exists()).toBe(true);
  });

  it("keeps one request in flight, and drops the answer for a note no longer shown", async () => {
    let release!: (value: unknown) => void;
    answers["Alpha.md"] = () => new Promise((done) => (release = done));
    answers["Beta.md"] = ready(answer([missing("beta")]));
    await open();
    changed({ vault_id: "A", generation: 1 });
    changed({ vault_id: "A", generation: 2 });
    await wrapper.setProps({ path: "Beta.md" });
    expect(noteWarnings).toHaveBeenCalledTimes(1);
    release(ready(answer([missing("alpha")])));
    await flushPromises();
    expect(noteWarnings.mock.calls.map((c) => c[0].path)).toEqual(["Alpha.md", "Beta.md"]);
    expect(words()).toContain("beta is required and missing.");
    expect(wrapper.text()).not.toContain("alpha is");
  });

  it("asks the registry only for a value that is not listed", async () => {
    await open();
    expect(ipc.typeRegistry).not.toHaveBeenCalled();
    await indexed("Alpha.md", ready(answer([{ kind: "not_in_values", field: "status", value: "x" }])));
    expect(ipc.typeRegistry).toHaveBeenCalledTimes(1);
  });
});

describe("what is read aloud", () => {
  it("is said once when the set changes, not on a redraw and not on coming back", async () => {
    await open();
    const first = "Alpha: owner is missing. due is missing. x is missing.";
    expect(live()).toBe(first);
    const node = wrapper.get('[data-testid="type-warnings-live"]').element;
    let writes = 0;
    const observer = new MutationObserver(() => (writes += 1));
    observer.observe(node, { childList: true, characterData: true, subtree: true });
    await indexed("Alpha.md", ready(answer([missing("owner"), missing("due"), missing("x")])));
    await wrapper.setProps({ dirty: true });
    await settle();
    expect(writes).toBe(0);
    await wrapper.setProps({ path: "Beta.md", dirty: false });
    await flushPromises();
    expect(live()).toBe("");
    await wrapper.setProps({ path: "Alpha.md" });
    await flushPromises();
    expect(bar().exists()).toBe(true);
    expect(live()).toBe("");
    await indexed("Alpha.md", ready(answer([missing("owner")])));
    expect(live()).toBe("Alpha: owner is missing.");
    observer.disconnect();
  });

  it("is said again for warnings that went and came back", async () => {
    await open();
    await indexed("Alpha.md", ready(answer([])));
    expect(live()).toBe("");
    await indexed("Alpha.md", ready(answer([missing("owner")])));
    expect(live()).toBe("Alpha: owner is missing.");
  });
});

describe("open and closed, by keyboard", () => {
  const rows = () => wrapper.findAll(".type-warnings-list li");

  it("opens into a list under a heading, and the arrows move between rows", async () => {
    await open();
    await find("type-warnings-toggle").trigger("click");
    await flushPromises();
    expect(find("type-warnings-toggle").attributes("aria-expanded")).toBe("true");
    expect(find("type-warnings-toggle").text()).toBe("Show fewer");
    expect(wrapper.get("h2").text()).toBe("Alpha, a project note");
    expect(rows().map((r) => r.text())).toEqual(["owner is required and missing.", "due is required and missing.", "x is required and missing."]);
    (rows()[0]!.element as HTMLElement).focus();
    for (const [k, at] of [["ArrowDown", 1], ["End", 2], ["ArrowDown", 2], ["Home", 0], ["ArrowUp", 0]] as const) {
      await key(document.activeElement!, k);
      expect(document.activeElement, k).toBe(rows()[at]!.element);
    }
    expect(rows().filter((r) => r.attributes("tabindex") === "0")).toHaveLength(1);
  });

  it("Esc closes the list, then returns to the editor, and goes no further", async () => {
    await open();
    await find("type-warnings-toggle").trigger("click");
    const first = await key(find("type-warnings-toggle").element, "Escape");
    expect(first.defaultPrevented).toBe(true);
    expect(rows()).toHaveLength(0);
    expect(document.activeElement).toBe(find("type-warnings-toggle").element);
    expect(wrapper.emitted("focus-editor")).toBeUndefined();
    await key(document.activeElement!, "Escape");
    expect(wrapper.emitted("focus-editor")).toHaveLength(1);
  });

  it("gives one warning in full and no button", async () => {
    answers["Alpha.md"] = ready(answer([{ kind: "unreadable", field: "due", reason: "quote" }]));
    await open();
    expect(words()).toContain("due in the properties can't be read: a quote never closes.");
    expect(find("type-warnings-toggle").exists()).toBe(false);
  });

  it("says once under the list what two unreadable rows share", async () => {
    answers["Alpha.md"] = ready(
      answer([
        { kind: "unreadable", field: "due", reason: "quote" },
        { kind: "unreadable", field: "people", reason: "syntax" },
      ]),
    );
    await open();
    await find("type-warnings-toggle").trigger("click");
    for (const row of rows()) expect(row.text()).not.toContain("Queries leave it out");
    expect(words()).toContain("Queries leave out values that can't be read. The note is unchanged.");
    expect(wrapper.findAll("code").length).toBeGreaterThan(0);
  });

  it("ends the list with how many were not listed", async () => {
    answers["Alpha.md"] = ready(answer([missing("owner"), missing("due")], { total: 500 }));
    await open();
    await find("type-warnings-toggle").trigger("click");
    expect(words()).toContain("and 498 more not listed");
  });

  it("closes an open list when no warning can be listed, and keeps focus on the bar", async () => {
    await open();
    await find("type-warnings-toggle").trigger("click");
    await indexed("Alpha.md", ready(answer([], { total: 3 })));
    await flushPromises();
    expect(words()).toContain("Alpha, project: 3 warnings, not listed because a name is very long.");
    expect(find("type-warnings-toggle").exists()).toBe(false);
    expect(document.activeElement).toBe(bar().element);
  });

  it("returns focus to the editor when it goes while focused", async () => {
    await open();
    (find("type-warnings-toggle").element as HTMLElement).focus();
    await indexed("Alpha.md", ready(answer([])));
    await flushPromises();
    expect(wrapper.emitted("focus-editor")).toHaveLength(1);
  });
});

describe("focus when an answer takes away what has it", () => {
  const rows = () => wrapper.findAll(".type-warnings-list li");

  it("goes to another row when the focused row goes", async () => {
    await open();
    await command();
    await flushPromises();
    await key(document.activeElement!, "ArrowDown");
    expect(document.activeElement).toBe(rows()[1]!.element);
    await indexed("Alpha.md", ready(answer([missing("owner"), missing("x")])));
    await flushPromises();
    expect(document.activeElement).toBe(rows()[1]!.element);
    expect(rows()[1]!.text()).toBe("x is required and missing.");
  });

  it("stays on the bar when two warnings become one and `Show all` had it", async () => {
    await open();
    (find("type-warnings-toggle").element as HTMLElement).focus();
    await indexed("Alpha.md", ready(answer([missing("owner")])));
    await flushPromises();
    expect(find("type-warnings-toggle").exists()).toBe(false);
    expect(document.activeElement).toBe(bar().element);
  });
});

describe("a bar with no button", () => {
  it.each<[string, NoteWarnings]>([
    ["one warning", answer([missing("owner")])],
    ["none that can be listed", answer([], { total: 3 })],
  ])("is described by its sentence: %s", async (_, value) => {
    answers["Alpha.md"] = ready(value);
    await open("Alpha.md", { dirty: true });
    await settle();
    const sentence = document.getElementById(bar().attributes("aria-describedby")!)!;
    expect(sentence.textContent).toContain("Alpha, project:");
    expect(sentence.textContent).not.toContain("(as last saved)");
    expect(words()).toContain("(as last saved)");
  });

  it("is not where there is a button", async () => {
    await open();
    expect(bar().attributes("aria-describedby")).toBeUndefined();
  });
});

describe("the first question", () => {
  it("waits for what it is told to wait for, and is one however many asked", async () => {
    let release!: () => void;
    const after = new Promise<void>((done) => (release = done));
    await open("Alpha.md", { after, indexKind: null });
    changed({ vault_id: "A", generation: 1 });
    await wrapper.setProps({ indexKind: "ready" });
    await flushPromises();
    expect(noteWarnings).not.toHaveBeenCalled();
    release();
    await flushPromises();
    expect(noteWarnings).toHaveBeenCalledTimes(1);
    expect(bar().exists()).toBe(true);
  });

  it("is asked again when the first index state the page sees is ready", async () => {
    answers["Alpha.md"] = { kind: "not_ready", state: { kind: "opening" } };
    await open("Alpha.md", { indexKind: null });
    expect(bar().exists()).toBe(false);
    answers["Alpha.md"] = ready(answer([missing("owner")]));
    await wrapper.setProps({ indexKind: "ready" });
    await flushPromises();
    expect(bar().exists()).toBe(true);
  });
});

describe("the command before an answer", () => {
  it("run before the first question is made waits for its answer", async () => {
    let release!: () => void;
    const after = new Promise<void>((done) => (release = done));
    await open("Alpha.md", { after });
    const asked = command();
    release();
    await asked;
    await flushPromises();
    expect(wrapper.emitted("say")).toBeUndefined();
    expect(document.activeElement).toBe(wrapper.get(".type-warnings-list li").element);
  });

  it("does not go on saying the index is not ready once it is", async () => {
    let release!: (value: unknown) => void;
    await open();
    await wrapper.setProps({ indexKind: "rebuilding" });
    answers["Alpha.md"] = () => new Promise((done) => (release = done));
    await wrapper.setProps({ indexKind: "ready" });
    const asked = command();
    await flushPromises();
    expect(wrapper.emitted("say")).toBeUndefined();
    answers["Alpha.md"] = ready(answer([missing("owner")])); // for the request the command is waiting for
    release(ready(answer([missing("owner")])));
    await asked;
    await flushPromises();
    expect(wrapper.emitted("say")).toBeUndefined();
    expect(bar().exists()).toBe(true);
  });
});

describe("listening for changes", () => {
  it("starts after what it is told to wait for, and before the first question", async () => {
    vi.mocked(ipc.onIndexChanged).mockClear();
    const order: string[] = [];
    let release!: () => void;
    const after = new Promise<void>((done) => (release = done));
    vi.mocked(ipc.onIndexChanged).mockImplementationOnce(async (handler) => {
      order.push("listen");
      changed = handler;
      return () => undefined;
    });
    answers["Alpha.md"] = () => (order.push("ask"), ready(answer([])));
    await open("Alpha.md", { after });
    expect(order).toEqual([]);
    release();
    await flushPromises();
    expect(order).toEqual(["listen", "ask"]);
  });
});

describe("what is announced under a cover", () => {
  it("says an answer that came under a viewer when the note comes back", async () => {
    await open();
    await wrapper.setProps({ covered: true });
    await indexed("Alpha.md", ready(answer([missing("owner")])));
    expect(live()).toBe("Alpha: owner is missing. due is missing. x is missing.");
    await wrapper.setProps({ covered: false });
    expect(live()).toBe("Alpha: owner is missing.");
  });

  it("says nothing by itself under the compare view, and still answers the command", async () => {
    let compare = true;
    await open("Alpha.md", { quiet: () => compare });
    expect(live()).toBe("");
    answers["Alpha.md"] = ready(answer([]));
    await indexed("Alpha.md", answers["Alpha.md"]);
    await command();
    await flushPromises();
    expect(live()).toBe("No type warnings.");
    compare = false;
  });
});

describe("the command", () => {
  it("opens the bar and focuses its first row", async () => {
    await open();
    await command();
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get(".type-warnings-list li").element);
  });

  it("focuses the bar itself when the closed bar says it all", async () => {
    answers["Alpha.md"] = ready(answer([missing("owner")]));
    await open();
    await command();
    expect(document.activeElement).toBe(bar().element);
  });

  const said = async (message: string) => {
    await command();
    await flushPromises();
    expect(live()).toBe(message);
    expect(wrapper.emitted("say")!.at(-1)).toEqual([message]);
  };
  const typeNote = ready(answer([], { type_name: null, check: { kind: "type_note", problems: [] } }));
  const undeclared = ready(answer([], { check: { kind: "undeclared" } }));

  it.each<[string, unknown, object]>([
    ["No type warnings.", ready(answer([])), {}],
    ["No type warnings (as last saved).", ready(answer([])), { dirty: true }],
    ["This note has no declared type.", undeclared, {}],
    ["This note has no declared type (as last saved).", undeclared, { dirty: true }],
    ["This type note has no problems.", typeNote, {}],
    ["This type note has no problems (as last saved).", typeNote, { dirty: true }],
    ["Types are updating.", ready(answer([], { check: { kind: "updating" } })), {}],
    ["This note hasn't been checked yet.", ready(null), {}],
    ["This note hasn't been checked since its last change.", ready(answer([], { indexed_hash: "old" })), {}],
    ["This note hasn't been checked since its last change.", ready(answer([], { indexed_hash: "old" })), { dirty: true }],
    ["This note hasn't been checked: the index is not ready.", ready(null), { indexKind: "rebuilding" }],
  ])("with nothing to show says: %s (%#)", async (message, value, props) => {
    answers["Alpha.md"] = value;
    await open("Alpha.md", props);
    await said(message);
  });

  it("after a failed request asks once more, and says so if that fails too", async () => {
    answers["Alpha.md"] = () => Promise.reject(new Error("no"));
    await open();
    await said("Serat couldn't check this note. Run Show type warnings to try again.");
    expect(noteWarnings).toHaveBeenCalledTimes(2);
  });

  it("after a failed request opens the bar from the second answer", async () => {
    answers["Alpha.md"] = () => Promise.reject(new Error("no"));
    await open();
    answers["Alpha.md"] = ready(answer([missing("owner"), missing("due")]));
    await command();
    await flushPromises();
    expect(noteWarnings).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(wrapper.get(".type-warnings-list li").element);
  });

  it("after a failed request waits past a request already in flight", async () => {
    answers["Alpha.md"] = () => Promise.reject(new Error("no"));
    await open();
    let release!: (value: unknown) => void;
    answers["Alpha.md"] = () => new Promise((done) => (release = done));
    changed({ vault_id: "A", generation: 2 });
    await flushPromises();
    const asked = command();
    answers["Alpha.md"] = ready(answer([missing("owner")]));
    release(ready(answer([])));
    await asked;
    await flushPromises();
    expect(noteWarnings).toHaveBeenCalledTimes(3);
    expect(document.activeElement).toBe(bar().element);
  });
});
