// #398 (NFR-REL-01, FR-EDT-01; ADR-0016): a throw in the editor that is not the parser's never leaves one note on
// screen with another's buffer, or text on screen that no save will carry.

import { completionStatus, startCompletion } from "@codemirror/autocomplete";
import { insertNewlineAndIndent, redo, redoDepth, undo, undoDepth } from "@codemirror/commands";
import { EditorState, StateEffect, StateField, type Transaction } from "@codemirror/state";
import { Decoration, EditorView, WidgetType } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { watchChoice } from "@/editor/linkChoice";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { FileWritten } from "@/ipc/generated/FileWritten";
import type { Patch } from "@/ipc/generated/Patch";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

/** How often the full layout was tried on a text it fails on. */
const attempts = vi.hoisted(() => ({ count: 0 }));

vi.mock("@/editor/links", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/editor/links")>();
  const { StateField } = await import("@codemirror/state");
  const failing = StateField.define({
    create(state) {
      if (state.doc.toString().includes("BOOM398")) attempts.count += 1;
      if (state.doc.toString().includes("BOOM398")) throw new Error("stub, #398");
      return 0;
    },
    update: (value) => value,
  });
  return { ...actual, linkExtensions: (deps: Parameters<typeof actual.linkExtensions>[0]) => [actual.linkExtensions(deps), failing] };
});

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

function harness() {
  const saved: Array<{ path: string; patches: Patch[] }> = [];
  const ipc = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn(async (args: { path: string; patches: Patch[] }): Promise<FileWritten> => {
      saved.push(args);
      return { path: args.path, hash: `h${saved.length}`, mtime_ms: 0, bytes: 0 };
    }),
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    rebaseBuffer: vi.fn().mockResolvedValue([]),
    readFile: vi.fn(),
    writeFile: vi.fn(),
    onExternalChange: vi.fn(async () => () => undefined),
    onClosing: vi.fn(async () => () => undefined),
    onClosingCancelled: vi.fn(async () => () => undefined),
    flushAck: vi.fn(),
  } as unknown as EditorIpcAdapter;
  const linkIpc = {
    resolveLinks: vi.fn().mockResolvedValue([]),
    noteAnchors: vi.fn(),
    switcherQuery: vi.fn(),
    onIndexChanged: vi.fn().mockResolvedValue(() => undefined),
  } as unknown as LinkIpcAdapter;
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc }, attachTo: document.body });
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const view = EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
  const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean>; triggerSave(): Promise<unknown> };
  /** What the editor last said of the plain line. */
  const told = () => (wrapper.emitted("plain-text")?.at(-1) as [{ shown: boolean; opening: number }] | undefined)?.[0];
  return { wrapper, view, api, saved, told, linkIpc };
}

beforeEach(() => void vi.spyOn(console, "warn").mockImplementation(() => undefined));
afterEach(() => {
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

const typed = (saved: Array<{ path: string; patches: Patch[] }>) => saved.map((s) => [s.path, s.patches.map((p) => p.insert)]);

describe("#398: a throw that is not the parser's", () => {
  it("while a note is laid out: the note is shown as plain text, and keys go into it", async () => {
    const { view, api, saved } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    expect(await api.loadNote("# BOOM398\n", "b.md", "h")).toBe(true);
    expect(view.state.doc.toString()).toBe("# BOOM398\n");
    view.dispatch({ changes: { from: 0, insert: "ZZ" } });
    await api.triggerSave();
    expect(typed(saved)).toEqual([["b.md", ["ZZ"]]]);
    // And the next note is laid out as usual.
    await api.loadNote("# gamma\n", "c.md", "h");
    expect(view.contentDOM.querySelector(".serat-heading-1, .cm-line span")).not.toBeNull();
  });

  class Failing extends WidgetType {
    toDOM(): HTMLElement {
      throw new Error("stub, #398");
    }
  }

  it("while a key press is drawn: the typed text is saved, and typing goes on", async () => {
    const { view, api, saved } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    const failing = StateField.define({
      create: () => Decoration.set([Decoration.widget({ widget: new Failing() }).range(0)]),
      update: (value, tr) => value.map(tr.changes),
      provide: (field) => EditorView.decorations.from(field),
    });
    view.dispatch({ changes: { from: 0, insert: "ZZ" }, effects: StateEffect.appendConfig.of(failing) });
    expect(view.contentDOM.textContent).toBe("ZZalpha");
    view.dispatch({ changes: { from: 2, insert: "Y" } });
    await api.triggerSave();
    expect(view.state.doc.toString()).toBe("ZZYalpha\n");
    expect(typed(saved)).toEqual([["a.md", ["ZZY"]]]);
  });
});

describe("#398 round 2", () => {
  class Failing extends WidgetType {
    toDOM(): HTMLElement {
      throw new Error("stub, #398");
    }
  }
  const drawFails = () =>
    StateEffect.appendConfig.of(
      StateField.define({
        create: () => Decoration.set([Decoration.widget({ widget: new Failing() }).range(0)]),
        update: (value, tr) => value.map(tr.changes),
        provide: (field) => EditorView.decorations.from(field),
      }),
    );
  const type = (view: EditorView, from: number, insert: string) =>
    view.dispatch({ changes: { from, insert }, selection: { anchor: from + insert.length }, userEvent: "input.type" });

  it("a draw that fails keeps the selection and the undo history", async () => {
    const { view, api } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    type(view, 0, "one ");
    view.dispatch({ effects: drawFails() });
    view.dispatch({ changes: { from: 10, insert: "two" }, userEvent: "input.paste" });
    expect(view.state.selection.main.head).toBe(4);
    expect(undoDepth(view.state)).toBeGreaterThan(0);
    while (undo(view)) continue;
    expect(view.state.doc.toString()).toBe("alpha\n");
    expect(redoDepth(view.state)).toBeGreaterThan(0);
  });

  it("a new state that cannot be computed keeps what was typed, and saves it", async () => {
    const { view, api, saved, told } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    const failing = StateField.define({
      create: () => 0,
      update: (value, tr) => {
        if (tr.newDoc.toString().includes("QQ")) throw new Error("stub, #398");
        return value;
      },
    });
    view.dispatch({ effects: StateEffect.appendConfig.of(failing) });
    type(view, 5, " QQ");
    expect(view.state.doc.toString()).toBe("alpha QQ\n");
    expect(view.state.selection.main.head).toBe(8);
    expect(told()?.shown).toBe(true);
    await api.triggerSave();
    expect(typed(saved)).toEqual([["a.md", [" QQ"]]]);
    undo(view);
    expect(view.state.doc.toString()).toBe("alpha\n");
  });

  /** A state field that throws on the transactions `when` names. */
  const throwsOn = (when: (tr: Transaction) => boolean, calls = { count: 0 }) =>
    StateEffect.appendConfig.of(
      StateField.define({
        create: () => 0,
        update: (value, tr) => {
          if (!when(tr)) return value;
          calls.count += 1;
          throw new Error("stub, #398");
        },
      }),
    );

  it("a selection whose new state throws is still set, so Enter and typing go where it was put", async () => {
    const { view, api, saved, told } = harness();
    await api.loadNote("one\ntwo\n", "a.md", "h");
    view.dispatch({ effects: throwsOn((tr) => !!tr.selection && !tr.docChanged) });
    view.dispatch({ selection: { anchor: 7 }, userEvent: "select.pointer" });
    expect(view.state.selection.main.head).toBe(7);
    expect(told()?.shown).toBe(true);
    insertNewlineAndIndent(view);
    expect(view.state.doc.toString()).toBe("one\ntwo\n\n");
    await api.triggerSave();
    expect(typed(saved)).toEqual([["a.md", ["\n"]]]);
    expect(undoDepth(view.state)).toBe(1);
  });

  it("what is made again in the plain state is still scrolled into view", async () => {
    const { view, api } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    view.dispatch({ effects: throwsOn((tr) => tr.newDoc.toString().includes("QQ")) });
    const dispatched = vi.spyOn(view, "dispatch");
    view.dispatch({ changes: { from: 5, insert: " QQ" }, selection: { anchor: 8 }, scrollIntoView: true, userEvent: "input.type" });
    expect(view.state.doc.toString()).toBe("alpha QQ\n");
    // The first call is the one above; the next is the replay's.
    expect(dispatched.mock.calls[1]![0]).toMatchObject({ scrollIntoView: true });
  });

  it("a plain state that throws too passes the error on, once", async () => {
    const { view, api } = harness();
    await api.loadNote("BOOM398\n", "a.md", "h");
    const calls = { count: 0 };
    view.dispatch({ effects: throwsOn((tr) => tr.docChanged, calls) });
    expect(() => type(view, 0, "x")).toThrow("stub, #398");
    expect(calls.count).toBe(1);
    expect(view.state.doc.toString()).toBe("BOOM398\n");
  });

  it("a transaction made for an older text is refused, not applied to the new one", async () => {
    const { view, api, told } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    const older = view.state.update({ changes: { from: 5, insert: "Z" } });
    view.dispatch({ changes: { from: 0, to: 1, insert: "A" } }); // the same length
    expect(() => view.dispatch(older)).toThrow(RangeError);
    expect(view.state.doc.toString()).toBe("Alpha\n");
    expect(told()?.shown).toBe(false);
  });

  it("does not say plain when the plain state could not be put in", async () => {
    const { view, api, told } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    vi.spyOn(view, "setState").mockImplementationOnce(() => {
      throw new Error("stub, during an update");
    });
    expect(() => view.dispatch({ effects: drawFails() })).toThrow("during an update");
    view.dispatch({ selection: { anchor: 0 } });
    expect(told()?.shown).toBe(false);
  });

  it.each(["undo", "redo"] as const)("an %s that throws is made from the history, and can be taken back", async (event) => {
    const { view, api } = harness();
    await api.loadNote("alpha\n", "a.md", "h");
    type(view, 0, "one ");
    if (event === "redo") undo(view);
    view.dispatch({ effects: throwsOn((tr) => tr.isUserEvent(event)) });
    (event === "undo" ? undo : redo)(view);
    expect(view.state.doc.toString()).toBe(event === "undo" ? "alpha\n" : "one alpha\n");
    expect([undoDepth(view.state), redoDepth(view.state)]).toEqual(event === "undo" ? [0, 1] : [1, 0]);
    (event === "undo" ? redo : undo)(view);
    expect(view.state.doc.toString()).toBe(event === "undo" ? "one alpha\n" : "alpha\n");
  });

  it("tries the full layout again after a pause, not on a key press and not twice on one text", async () => {
    vi.useFakeTimers();
    try {
      const { view, api, told } = harness();
      attempts.count = 0;
      await api.loadNote("BOOM398\n", "a.md", "h");
      expect(told()?.shown).toBe(true);
      const opening = told()!.opening;
      expect(attempts.count).toBe(1);
      await vi.advanceTimersByTimeAsync(5000);
      expect(attempts.count).toBe(1); // the same text

      type(view, 0, "x");
      type(view, 1, "y");
      expect(attempts.count).toBe(1); // nothing on a key press
      await vi.advanceTimersByTimeAsync(1100);
      expect(attempts.count).toBe(2); // once, after the pause
      expect(told()?.shown).toBe(true);

      view.dispatch({ changes: { from: 2, to: 9 }, userEvent: "delete" });
      view.dispatch({ selection: { anchor: 1 } });
      await vi.advanceTimersByTimeAsync(1100);
      expect(told()).toEqual({ shown: false, opening });
      expect(view.state.selection.main.head).toBe(1);
      expect(undoDepth(view.state)).toBeGreaterThan(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("tries again when live preview is switched on", async () => {
    const { view, api, told, wrapper } = harness();
    await api.loadNote("BOOM398\n", "a.md", "h");
    await wrapper.setProps({ livePreview: false });
    view.dispatch({ changes: { from: 0, to: 7, insert: "fine" } });
    expect(told()?.shown).toBe(true);
    await wrapper.setProps({ livePreview: true });
    expect(told()?.shown).toBe(false);
  });

  it("another note is a new opening, without the line", async () => {
    const { api, told } = harness();
    await api.loadNote("BOOM398\n", "a.md", "h");
    const first = told()!.opening;
    await api.loadNote("fine\n", "b.md", "h");
    expect(told()!.shown).toBe(false);
    expect(told()!.opening).toBeGreaterThan(first);
  });
});

// #436 joined to #398: a plain note is made without the editor's usual parts, and a link can still be chosen in it.
describe("#436 in a note shown as plain text", () => {
  type Api = { insertLink(file: { path: string; note: boolean }): Promise<string | false | null> };
  const b = { path: "b.md", note: true };

  async function plainNote() {
    const made = harness();
    vi.mocked(made.linkIpc.resolveLinks).mockImplementation(async ({ targets }) =>
      targets.map((target) => ({ target, path: "b.md", subpath_found: null, via: "index" as const })),
    );
    await made.api.loadNote("# BOOM398\n", "a.md", "h");
    expect(made.told()?.shown).toBe(true);
    return { ...made, insertLink: (made.api as unknown as Api).insertLink };
  }

  it("Insert link writes the link, and one undo takes it back", async () => {
    const { view, insertLink } = await plainNote();
    await expect(insertLink(b)).resolves.toBeNull();
    expect(view.state.doc.toString()).toBe("[[b]]# BOOM398\n");
    undo(view);
    expect(view.state.doc.toString()).toBe("# BOOM398\n");
  });

  it("writes nothing and says nothing when the caret moved while the index was asked", async () => {
    const { view, insertLink } = await plainNote();
    const asked = insertLink(b);
    view.dispatch({ selection: { anchor: 3 } });
    await expect(asked).resolves.toBeNull();
    expect(view.state.doc.toString()).toBe("# BOOM398\n");
  });

  it("completion offers nothing, asks nothing and throws nothing", async () => {
    const { view, linkIpc } = await plainNote();
    view.dispatch({ changes: { from: 0, insert: "[[bb" }, selection: { anchor: 4 }, userEvent: "input.type" });
    startCompletion(view);
    await new Promise((done) => setTimeout(done, 200));
    expect(completionStatus(view.state)).toBeNull();
    expect(linkIpc.switcherQuery).not.toHaveBeenCalled();
  });

  it("the watch over a choice copes with a state that does not keep its count", () => {
    const view = new EditorView({ state: EditorState.create({ doc: "ab" }) });
    const since = watchChoice(view, () => false);
    expect(since()).toBe("nothing");
    view.dispatch({ selection: { anchor: 1 } });
    expect(since()).toBe("moved on");
    const again = watchChoice(view, () => false);
    view.dispatch({ changes: { from: 0, insert: "x" } });
    expect(again()).toBe("moved on");
    view.destroy();
  });
});
