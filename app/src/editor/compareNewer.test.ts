// Task #434 (FR-VLT-05, NFR-REL-01, NFR-USE-02, US-06; ADR-0008, ADR-0016): the file changes again while the
// comparison is open (external-change-notice.md). The names carry the test plan's numbers.

import { EditorView } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

const OLDER = "The file changed on disk again. This is the older text.";
const flush = () => vi.advanceTimersByTimeAsync(0);
const written = { path: "a.md", hash: "h9", mtime_ms: 0, bytes: 0 };
const stale = (current_hash: string) => ({ kind: "stale_hash", path: "a.md", current_hash });
const whole = (word: string) => [{ from: { line: 0, col: 0 }, to: { line: 0, col: 3 }, insert: word }];
const changed = (base_hash: string, new_hash: string, word: string): ExternalChange => ({
  kind: "changed",
  vault_id: "v",
  path: "a.md",
  base_hash,
  new_hash,
  edits: whole(word),
  whole: false,
});

/** The file on disk: its first line and its hash. serat-app holds the base "h0". */
function disk() {
  const now = { word: "THEIRS", hash: "h2" };
  return {
    now,
    text: () => `${now.word}\ntwo\nthree`,
    diff: async () => (now.hash === "h0" ? null : changed("h0", now.hash, now.word)),
  };
}

async function harness(overrides: Partial<EditorIpcAdapter> = {}) {
  let emit: (c: ExternalChange) => void = () => undefined;
  const file = disk();
  const ipc: EditorIpcAdapter = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn().mockRejectedValue(stale("h2")),
    requestExternalDiff: vi.fn(file.diff),
    rebaseBuffer: vi.fn(async (args: { disk_hash: string }) => {
      if (args.disk_hash !== file.now.hash) throw stale(file.now.hash);
      return [];
    }),
    readFile: vi.fn(async () => ({ path: "a.md", text: file.text(), hash: file.now.hash, mtime_ms: 0, bytes: 0 })),
    writeFile: vi.fn().mockResolvedValue(written),
    onExternalChange: vi.fn(async (h: (c: ExternalChange) => void) => {
      emit = h;
      return () => undefined;
    }),
    onClosing: vi.fn().mockResolvedValue(() => undefined),
    onClosingCancelled: vi.fn().mockResolvedValue(() => undefined),
    flushAck: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
  const linkIpc: LinkIpcAdapter = {
    resolveLinks: vi.fn().mockResolvedValue([]),
    noteAnchors: vi.fn(),
    switcherQuery: vi.fn(),
    onIndexChanged: vi.fn().mockResolvedValue(() => undefined),
  };
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc }, attachTo: document.body });
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const view = EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
  const api = wrapper.vm as unknown as {
    loadNote(t: string, p: string, h: string): Promise<boolean>;
    getText(): string;
    compareWithDisk(): Promise<void>;
    baseHash(): string | null;
  };
  await api.loadNote("one\ntwo\nthree", "a.md", "h0");
  const at = (id: string) => wrapper.find(`[data-testid="${id}"]`);
  const press = async (id: string, detail = 1) => {
    at(id).element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
    await flush();
  };
  const h = {
    ipc,
    wrapper,
    view,
    api,
    file,
    at,
    press,
    /** The file changes, and the change is reported as serat-app does: against the base it moved to last. */
    async change(word: string, hash: string, base = file.now.hash) {
      Object.assign(file.now, { word, hash });
      emit(changed(base, hash, word));
      await flush();
    },
    send: async (c: ExternalChange) => {
      emit(c);
      await flush();
    },
    shown: () => at("compare-disk").findAll(".ln")[0]!.text(),
    said: () => at("compare-status").text(),
    held: () => at("compare-take-theirs").attributes("aria-disabled") === "true",
    text: () => api.getText().split("\n")[0],
    /** A conflict with the view open on it. */
    async compare() {
      view.dispatch({ changes: { from: 0, to: 3, insert: "MINE" } });
      emit(changed("h0", "h2", "THEIRS"));
      await flush();
      await press("compare");
      expect(at("external-compare").exists()).toBe(true);
    },
    /** The view opened from the *Not saved* line. */
    async compareFromLine() {
      view.dispatch({ changes: { from: 0, to: 3, insert: "MINE" } });
      await api.compareWithDisk();
      await flush();
    },
  };
  return h;
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("the newer text is held, not swapped in", () => {
  it("TC-264: the columns stay, a row says so once, and the choices are held but focusable", async () => {
    const h = await harness();
    await h.compare();
    expect(h.said()).toBe("");
    const focus = document.activeElement;
    await h.change("NEWER", "h3");
    expect(h.shown()).toBe("THEIRS");
    expect(h.said()).toBe(OLDER);
    expect(h.at("compare-status").attributes("role")).toBe("status");
    expect(document.activeElement).toBe(focus);
    for (const id of ["compare-keep-mine", "compare-take-theirs"]) {
      expect(h.at(id).attributes("aria-disabled")).toBe("true");
      expect(h.at(id).attributes("disabled")).toBeUndefined();
      expect(h.wrapper.find(`#${h.at(id).attributes("aria-describedby")}`).text()).toBe(OLDER);
    }
    // The row is after the header, so that no button of the header moves.
    expect(h.at("compare-show-newer").element.closest("header")).toBeNull();
    let changes = 0;
    new MutationObserver(() => (changes += 1)).observe(h.at("compare-status").element, { childList: true, characterData: true, subtree: true });
    await h.change("THIRD", "h4");
    expect(h.said()).toBe(OLDER);
    expect(changes).toBe(0);
    expect(h.shown()).toBe("THEIRS");
  });

  it.each(["compare-take-theirs", "compare-keep-mine"])("TC-265: %s pressed as the change arrives does nothing", async (id) => {
    let answer: (c: ExternalChange) => void = () => undefined;
    const h = await harness();
    await h.compare();
    vi.mocked(h.ipc.requestExternalDiff).mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    Object.assign(h.file.now, { word: "NEWER", hash: "h3" });
    void h.send(changed("h2", "h3", "NEWER")); // the view is not yet told
    expect(h.held()).toBe(false);
    await h.press(id);
    expect(h.ipc.rebaseBuffer).not.toHaveBeenCalled();
    expect(h.text()).toBe("MINE");
    expect(h.api.baseHash()).toBe("h0");
    answer(changed("h0", "h3", "NEWER"));
    await flush();
    expect(h.held()).toBe(true);
  });

  it("TC-266: *Keep mine* on a change not yet reported: refused, nothing written, and the view takes the held state", async () => {
    const h = await harness();
    await h.compare();
    Object.assign(h.file.now, { word: "NEWER", hash: "h3" });
    await h.press("compare-keep-mine");
    expect(h.at("external-compare").exists()).toBe(true);
    expect(h.said()).toBe(OLDER);
    expect(h.shown()).toBe("THEIRS");
    expect(h.text()).toBe("MINE");
    expect(h.api.baseHash()).toBe("h0");
  });
});

describe("*Show newer text* (TC-267, TC-268)", () => {
  it("shows the newest text, gives the view the focus, says so, and the choices act on it", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    await h.change("NEWEST", "h4");
    const columns = h.at("compare-disk").element;
    await h.press("compare-show-newer");
    expect(h.shown()).toBe("NEWEST");
    expect(h.at("compare-disk").element).toBe(columns); // the same scroller, so its place is kept
    expect(h.at("compare-show-newer").exists()).toBe(false);
    expect(h.said()).toBe("Showing the newer text.");
    expect(document.activeElement).toBe(h.at("external-compare").element);
    expect(h.held()).toBe(false);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("NEWEST");
    expect(h.at("external-compare").exists()).toBe(false);
  });

  it("the second press of a double click does nothing", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    const reads = () => vi.mocked(h.ipc.readFile).mock.calls.length;
    const before = reads();
    await h.press("compare-show-newer", 2);
    expect(reads()).toBe(before);
  });

  it("a read that fails says so at each press, holds the choices and changes nothing", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    vi.mocked(h.ipc.readFile).mockRejectedValue({ kind: "io" });
    const spoken: string[] = [];
    new MutationObserver(() => spoken.push(h.at("compare-status").element.textContent!)).observe(h.at("compare-status").element, {
      childList: true,
      characterData: true,
      subtree: true,
    });
    for (let press = 0; press < 2; press += 1) {
      await h.press("compare-show-newer");
      expect(h.said()).toBe("Serat could not read the newer text. Nothing was changed.");
    }
    expect(spoken.filter((words) => words.startsWith("Serat"))).toHaveLength(2);
    expect(h.held()).toBe(true);
    expect(h.shown()).toBe("THEIRS");
    expect(h.text()).toBe("MINE");
  });

  it("*Keep mine* that cannot read the file says so, and the choices stay usable", async () => {
    const h = await harness();
    await h.compare();
    vi.mocked(h.ipc.rebaseBuffer).mockRejectedValueOnce({ kind: "io" });
    await h.press("compare-keep-mine");
    expect(h.said()).toBe("Serat could not read the file on disk. Nothing was changed.");
    expect(h.held()).toBe(false);
    expect(h.at("compare-show-newer").exists()).toBe(false);
    await h.press("compare-keep-mine");
    expect(h.at("external-compare").exists()).toBe(false);
    expect(h.text()).toBe("MINE");
  });
});

describe("the disk returns (TC-269)", () => {
  it("to the text shown: the row goes and the choices work", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    await h.change("THEIRS", "h2");
    expect(h.said()).toBe("");
    expect(h.held()).toBe(false);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("THEIRS");
  });

  it("to the last save: the view closes and says so", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    await h.change("one", "h0");
    expect(h.at("external-compare").exists()).toBe(false);
    expect(h.wrapper.text()).toContain("matches your last save");
    expect(h.at("external-conflict").exists()).toBe(false);
    expect(h.text()).toBe("MINE");
  });

  it("so that nothing conflicts: the view closes and the change is merged", async () => {
    const h = await harness();
    await h.compare();
    vi.mocked(h.ipc.requestExternalDiff).mockResolvedValue({
      ...changed("h0", "h3", ""),
      edits: [{ from: { line: 2, col: 0 }, to: { line: 2, col: 5 }, insert: "THREE" }],
    } as ExternalChange);
    await h.change("NEWER", "h3");
    expect(h.at("external-compare").exists()).toBe(false);
    expect(h.api.getText()).toBe("MINE\ntwo\nTHREE");
  });
});

it("TC-270: the view from the *Not saved* line takes the row and the button, and no choice", async () => {
  const h = await harness();
  await h.compareFromLine();
  expect(h.at("compare-take-theirs").exists()).toBe(false);
  await h.change("NEWER", "h3");
  expect(h.said()).toBe(OLDER);
  await h.press("compare-show-newer");
  expect(h.shown()).toBe("NEWER");
  expect(h.said()).toBe("Showing the newer text.");
  expect(h.at("compare-show-newer").exists()).toBe(false);
  expect(h.at("compare-take-theirs").exists()).toBe(false);
});

it("TC-270: a change merged under that view is still shown by the button", async () => {
  const h = await harness();
  await h.compareFromLine();
  Object.assign(h.file.now, { word: "NEWER", hash: "h3" });
  await h.send({ ...changed("h0", "h3", ""), edits: [{ from: { line: 2, col: 0 }, to: { line: 2, col: 5 }, insert: "THREE" }] } as ExternalChange);
  expect(h.said()).toBe(OLDER);
  await h.press("compare-show-newer");
  expect(h.shown()).toBe("NEWER");
  expect(h.at("external-compare").exists()).toBe(true);
});

describe("TC-271: the file is deleted while the view is open", () => {
  const gone: ExternalChange = { kind: "deleted", path: "a.md", vault_id: "v" };

  it.each([
    ["on a conflict, with the focus in it", "compare"],
    ["from the line, with the focus in it", "compareFromLine"],
  ] as const)("%s: it closes, the notice says so, and the editor has the focus", async (_, open) => {
    const h = await harness();
    await h[open]();
    expect(document.activeElement).toBe(h.at("external-compare").element);
    await h.send(gone);
    expect(h.at("external-compare").exists()).toBe(false);
    expect(h.at("external-conflict").exists()).toBe(false);
    expect(h.at("external-notice").text()).toContain("deleted on disk");
    expect(h.at("external-notice").attributes("role")).toBe("status");
    expect(h.view.hasFocus).toBe(true);
    expect(h.text()).toBe("MINE");
  });

  it("focus elsewhere is not moved", async () => {
    const h = await harness();
    await h.compare();
    const elsewhere = document.body.appendChild(document.createElement("button"));
    elsewhere.focus();
    await h.send(gone);
    expect(document.activeElement).toBe(elsewhere);
  });
});

// Review of #434 (S1, S2 and the nit): each test fails without the line it covers.
describe("an older answer does not wipe out a newer change already reported", () => {
  const later = <T>() => {
    let resolve!: (v: T) => void;
    return { promise: new Promise<T>((r) => (resolve = r)), resolve };
  };
  const read = (word: string, hash: string) => ({ path: "a.md", text: `${word}\ntwo\nthree`, hash, mtime_ms: 0, bytes: 0 });

  it("*Show newer text*: a change reported during the read holds the choices over what was read", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    const slow = later<ReturnType<typeof read>>();
    vi.mocked(h.ipc.readFile).mockReturnValueOnce(slow.promise);
    await h.press("compare-show-newer");
    await h.change("NEWEST", "h4");
    slow.resolve(read("NEWER", "h3"));
    await flush();
    expect(h.shown()).toBe("NEWER");
    expect(h.held()).toBe(true);
    expect(h.said()).toBe(OLDER);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("MINE");
    await h.press("compare-show-newer");
    expect(h.shown()).toBe("NEWEST");
    expect(h.held()).toBe(false);
  });

  it.each([
    ["the difference of before", changed("h0", "h2", "THEIRS")],
    ["that nothing differs", null],
  ])("*Compare*: an answer with %s, overtaken by a reported change, opens held", async (_, answer) => {
    const h = await harness();
    h.view.dispatch({ changes: { from: 0, to: 3, insert: "MINE" } });
    await h.send(changed("h0", "h2", "THEIRS"));
    const slow = later<ExternalChange | null>();
    vi.mocked(h.ipc.requestExternalDiff).mockReturnValueOnce(slow.promise);
    await h.press("compare");
    await h.change("NEWER", "h3");
    // "Nothing differs" comes with no text of its own: the one of the conflict it was asked for is shown.
    Object.assign(h.file.now, answer ? {} : { word: "THEIRS", hash: "h2" });
    slow.resolve(answer);
    await flush();
    expect(h.shown()).toBe("THEIRS");
    expect(h.held()).toBe(true);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("MINE");
  });

  it("the choices stay held when the newer difference cannot be requested", async () => {
    const h = await harness();
    await h.compare();
    vi.mocked(h.ipc.requestExternalDiff).mockRejectedValueOnce({ kind: "io" });
    Object.assign(h.file.now, { word: "NEWER", hash: "h3" });
    await h.press("compare-keep-mine"); // refused as stale: the newer difference is asked for
    expect(h.held()).toBe(true);
    expect(h.said()).toBe(OLDER);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("MINE");
  });

  it("*Show newer text* on a change not reported yet: the choices act on what is then shown", async () => {
    const h = await harness();
    await h.compare();
    await h.change("NEWER", "h3");
    Object.assign(h.file.now, { word: "NEWEST", hash: "h4" });
    await h.press("compare-show-newer");
    expect(h.shown()).toBe("NEWEST");
    expect(h.held()).toBe(false);
    await h.press("compare-take-theirs");
    expect(h.text()).toBe("NEWEST");
  });

  it("*Show newer text* answered during a switch changes nothing", async () => {
    let close: (c: AppClosing) => void = () => undefined;
    const h = await harness({
      onClosing: vi.fn(async (handler: (c: AppClosing) => void) => {
        close = handler;
        return () => undefined;
      }),
    });
    await h.compare();
    await h.change("NEWER", "h3");
    const slow = later<ReturnType<typeof read>>();
    vi.mocked(h.ipc.readFile).mockReturnValueOnce(slow.promise);
    await h.press("compare-show-newer");
    close({ vault_id: "v", attempt: 1, deadline_ms: 2000 });
    await flush();
    slow.resolve(read("NEWER", "h3"));
    await flush();
    expect(h.shown()).toBe("THEIRS");
    expect(h.held()).toBe(true);
  });
});

// The two paths of *Compare* on the notice that the review of #434 found untested.
describe("*Compare* on the card while the file keeps changing", () => {
  /** A card whose difference is asked for again at *Compare*: `hold` keeps the next answer of `command`. */
  async function card() {
    const h = await harness();
    h.view.dispatch({ changes: { from: 0, to: 3, insert: "MINE" } });
    await h.send(changed("h0", "h2", "THEIRS"));
    return h;
  }

  it("a change reported while the newer text is read is what the card then offers", async () => {
    const h = await card();
    let read!: () => void;
    vi.mocked(h.ipc.requestExternalDiff).mockRejectedValueOnce(stale("h2")).mockImplementation(() => new Promise(() => {}));
    vi.mocked(h.ipc.readFile).mockImplementationOnce(() => {
      const answer = { path: "a.md", text: h.file.text(), hash: h.file.now.hash, mtime_ms: 0, bytes: 0 };
      return new Promise((resolve) => (read = () => resolve(answer)));
    });
    await h.press("compare");
    // Reported against another base than the buffer's: it is asked about, and that answer does not come.
    await h.change("NEWEST", "h3", "h1");
    read();
    await flush();
    await h.press("compare-close");
    await h.press("take-theirs");
    expect(h.text()).toBe("NEWEST");
  });

  it("nothing is read or opened for a conflict that was merged meanwhile", async () => {
    const h = await card();
    let answer!: (c: ExternalChange) => void;
    vi.mocked(h.ipc.requestExternalDiff).mockImplementationOnce(() => new Promise((resolve) => (answer = resolve as never)));
    await h.press("compare");
    // A later change on another line only: it merges with what was typed, and the card goes.
    Object.assign(h.file.now, { word: "one", hash: "h3" });
    await h.send({ ...(changed("h0", "h3", "one") as Extract<ExternalChange, { kind: "changed" }>), edits: [{ from: { line: 2, col: 0 }, to: { line: 2, col: 0 }, insert: "new " }] });
    expect(h.at("external-conflict").exists()).toBe(false);
    answer(changed("h0", "h2", "THEIRS"));
    await flush();
    expect(h.ipc.readFile).not.toHaveBeenCalled();
    expect(h.at("external-compare").exists()).toBe(false);
    expect(h.at("external-conflict").exists()).toBe(false);
    expect(h.api.getText()).toBe("MINE\ntwo\nnew three");
  });
});
